//! Exceptions et interruptions x86_64, sans accès au matériel : format du
//! cadre de trappe ([`TrapFrame`]) que le chemin commun des points d'entrée
//! du noyau construit, décodage des exceptions (nom, code d'erreur, bits du
//! code d'une faute de page) et description d'une faute, attribution des
//! vecteurs et des piles de secours, encodage des descripteurs de la GDT,
//! de l'IDT et du TSS.
//!
//! Références : Intel SDM, vol. 3A (253668-093) — tableau 7-1 (exceptions),
//! figure 7-11 (code d'erreur d'une faute de page), figure 7-8 (portes de
//! l'IDT en mode 64 bits), 7.14.2 (cadre empilé), 7.14.5 (IST), figure 10-4
//! (descripteur de TSS), figure 10-11 (TSS 64 bits), tableau 3-2 (types des
//! descripteurs système) ; vol. 2B, `SYSCALL` et `SYSRET` (ordre des
//! sélecteurs).
#![no_std]
#![forbid(unsafe_code)]

use core::fmt;

// --- Cadre de trappe -------------------------------------------------------

/// Registres sauvés par le chemin commun des points d'entrée, puis vecteur,
/// code d'erreur (réel, ou 0 poussé par le point d'entrée quand le
/// processeur n'en empile pas) et cadre empilé par le processeur.
///
/// Ordre en mémoire, de l'adresse la plus basse à la plus haute : l'inverse
/// des `push` du chemin commun (`rax` poussé le premier, `r15` le dernier),
/// puis ce que le point d'entrée et le processeur ont poussé avant.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    /// Numéro du vecteur, poussé par le point d'entrée.
    pub vector: u64,
    /// Code d'erreur du processeur, ou 0.
    pub error_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}

/// Registres généraux sauvés par le chemin commun (tous sauf `rsp`).
pub const SAVED_REGISTERS: usize = 15;

/// Taille de [`TrapFrame`] : 22 mots de 8 octets, multiple de 16 — le
/// processeur aligne la pile sur 16 octets avant d'empiler son cadre
/// (SDM vol. 3A, 7.14.2), qui fait 48 octets avec le code d'erreur ; le
/// vecteur et les 15 registres en ajoutent 128 : la pile reste alignée sur
/// 16 octets pour l'appel de la fonction Rust.
pub const TRAP_FRAME_SIZE: usize = 22 * 8;

const _: () = assert!(size_of::<TrapFrame>() == TRAP_FRAME_SIZE);

// --- Exceptions ------------------------------------------------------------

/// Vecteur de la faute de protection générale (`#GP`).
pub const GENERAL_PROTECTION: u8 = 13;

/// Vecteur de la double faute (`#DF`).
pub const DOUBLE_FAULT: u8 = 8;
/// Vecteur de l'interruption non masquable.
pub const NMI: u8 = 2;
/// Vecteur de l'erreur machine (`#MC`).
pub const MACHINE_CHECK: u8 = 18;
/// Vecteur de la faute de page (`#PF`).
pub const PAGE_FAULT: u8 = 14;
/// Vecteur du point d'arrêt (`int3`, `#BP`).
pub const BREAKPOINT: u8 = 3;

/// Une exception du processeur (vecteurs 0 à 31).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exception {
    /// Mnémonique du SDM (`#PF`…), `--` pour une exception sans mnémonique.
    pub mnemonic: &'static str,
    /// Nom écrit dans la panique.
    pub name: &'static str,
    /// Le processeur empile un code d'erreur.
    pub error_code: bool,
}

/// Vecteurs des exceptions pour lesquelles le processeur empile un code
/// d'erreur (SDM vol. 3A, tableau 7-1) : `#DF`, `#TS`, `#NP`, `#SS`, `#GP`,
/// `#PF`, `#AC`, `#CP` ; et, chez AMD (APM vol. 2, 24593 rév. 3.38,
/// 15.35.5 et 15.12.20), `#VC` et `#SX`. Les points d'entrée du noyau en suivent la même
/// liste ; un écart décale le cadre, ce que le noyau détecte (pile mal
/// alignée).
pub const ERROR_CODE_VECTORS: [u8; 10] = [8, 10, 11, 12, 13, 14, 17, 21, 29, 30];

const fn exc(mnemonic: &'static str, name: &'static str, error_code: bool) -> Exception {
    Exception {
        mnemonic,
        name,
        error_code,
    }
}

/// Exceptions 0 à 31 : 0 à 21 d'après le SDM (vol. 3A, tableau 7-1), 28 à
/// 30 d'après AMD (APM vol. 2, tableau 8-1, 8.2.21 à 8.2.23) ; les autres
/// sont réservées.
const EXCEPTIONS: [Exception; 32] = [
    exc("#DE", "divide error", false),
    exc("#DB", "debug exception", false),
    exc("NMI", "non-maskable interrupt", false),
    exc("#BP", "breakpoint", false),
    exc("#OF", "overflow", false),
    exc("#BR", "bound range exceeded", false),
    exc("#UD", "invalid opcode", false),
    exc("#NM", "device not available", false),
    exc("#DF", "double fault", true),
    exc("--", "coprocessor segment overrun", false),
    exc("#TS", "invalid TSS", true),
    exc("#NP", "segment not present", true),
    exc("#SS", "stack-segment fault", true),
    exc("#GP", "general protection fault", true),
    exc("#PF", "page fault", true),
    exc("--", "reserved exception", false),
    exc("#MF", "x87 floating-point error", false),
    exc("#AC", "alignment check", true),
    exc("#MC", "machine check", false),
    exc("#XM", "SIMD floating-point exception", false),
    exc("#VE", "virtualization exception", false),
    exc("#CP", "control protection exception", true),
    RESERVED,
    RESERVED,
    RESERVED,
    RESERVED,
    RESERVED,
    RESERVED,
    exc("#HV", "hypervisor injection exception", false),
    exc("#VC", "VMM communication exception", true),
    exc("#SX", "security exception", true),
    RESERVED,
];

/// Exception réservée, sans code d'erreur.
const RESERVED: Exception = exc("--", "reserved exception", false);

/// L'exception du vecteur `vector`, `None` au-delà de 31 (interruption).
/// Les vecteurs réservés sont décrits comme une exception réservée, sans
/// code d'erreur.
pub fn exception(vector: u8) -> Option<Exception> {
    EXCEPTIONS.get(usize::from(vector)).copied()
}

/// Vrai si le processeur empile un code d'erreur pour `vector`.
pub fn has_error_code(vector: u8) -> bool {
    exception(vector).is_some_and(|e| e.error_code)
}

/// Code d'erreur d'une faute de page (SDM vol. 3A, figure 7-11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageFaultError(pub u64);

impl PageFaultError {
    fn bit(self, n: u32) -> bool {
        self.0 & (1 << n) != 0
    }
    /// P : violation de droits sur une page présente (sinon page absente).
    pub fn present(self) -> bool {
        self.bit(0)
    }
    /// W/R : accès en écriture (sinon en lecture).
    pub fn write(self) -> bool {
        self.bit(1)
    }
    /// U/S : accès en mode utilisateur (sinon superviseur).
    pub fn user(self) -> bool {
        self.bit(2)
    }
    /// RSVD : bit réservé à 1 dans une entrée de table.
    pub fn reserved_bit(self) -> bool {
        self.bit(3)
    }
    /// I/D : lecture d'instruction.
    pub fn instruction_fetch(self) -> bool {
        self.bit(4)
    }
    /// PK : clé de protection.
    pub fn protection_key(self) -> bool {
        self.bit(5)
    }
    /// SS : accès à une pile fantôme.
    pub fn shadow_stack(self) -> bool {
        self.bit(6)
    }
    /// HLAT : pendant la pagination HLAT.
    pub fn hlat(self) -> bool {
        self.bit(7)
    }
    /// SGX : contrôle d'accès propre à SGX.
    pub fn sgx(self) -> bool {
        self.bit(15)
    }
}

impl fmt::Display for PageFaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cause = if self.present() {
            "protection violation"
        } else {
            "not present"
        };
        let access = if self.instruction_fetch() {
            "instruction fetch"
        } else if self.write() {
            "write"
        } else {
            "read"
        };
        let mode = if self.user() { "user" } else { "supervisor" };
        write!(f, "{cause}, {access}, {mode}")?;
        for (set, name) in [
            (self.reserved_bit(), "reserved bit"),
            (self.protection_key(), "protection key"),
            (self.shadow_stack(), "shadow stack"),
            (self.hlat(), "HLAT"),
            (self.sgx(), "SGX"),
        ] {
            if set {
                write!(f, ", {name}")?;
            }
        }
        Ok(())
    }
}

/// Description d'une trappe fatale, écrite par la panique du noyau :
/// `<nom> at rip <rip>[, error <code>[ (<bits d'une faute de page>)]][, cr2
/// <cr2>]` ; une interruption qui n'est pas une exception est nommée par
/// son vecteur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Description {
    vector: u64,
    error_code: u64,
    rip: u64,
    cr2: u64,
}

/// Description de la trappe `frame` ; `cr2` (adresse fautive) n'est écrit
/// que pour une faute de page.
pub fn describe(frame: &TrapFrame, cr2: u64) -> Description {
    Description {
        vector: frame.vector,
        error_code: frame.error_code,
        rip: frame.rip,
        cr2,
    }
}

impl fmt::Display for Description {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let exception = u8::try_from(self.vector).ok().and_then(exception);
        let Some(e) = exception else {
            return write!(
                f,
                "unexpected interrupt (vector {}) at rip {:#x}",
                self.vector, self.rip
            );
        };
        write!(f, "{} at rip {:#x}", e.name, self.rip)?;
        if e.error_code {
            write!(f, ", error {:#x}", self.error_code)?;
        }
        if self.vector == u64::from(PAGE_FAULT) {
            write!(
                f,
                " ({}), cr2 {:#x}",
                PageFaultError(self.error_code),
                self.cr2
            )?;
        }
        Ok(())
    }
}

/// Vrai si la trappe `vector` vient sans doute d'un débordement de pile :
/// faute de page, ou double faute (la faute de page n'a pas pu être
/// empilée), dont l'adresse fautive `cr2` est dans la page de garde qui
/// commence à `guard`.
pub fn is_stack_overflow(vector: u8, cr2: u64, guard: u64) -> bool {
    (vector == PAGE_FAULT || vector == DOUBLE_FAULT) && cr2 >= guard && cr2 - guard < 4096
}

/// Indice de la pile débordée parmi `count` piles dont les gardes
/// commencent à `base`, `base + stride`, … (0.25.0) : comme
/// [`is_stack_overflow`] pour chacune.
pub fn overflowed_stack(vector: u8, cr2: u64, base: u64, stride: u64, count: u64) -> Option<u64> {
    let index = cr2.checked_sub(base)? / stride.max(1);
    (index < count && is_stack_overflow(vector, cr2, base + index * stride)).then_some(index)
}

/// Motif peint sur une pile neuve pour en mesurer la profondeur atteinte
/// (0.17.2).
pub const STACK_PAINT: u64 = 0x5EA1_5EA1_5EA1_5EA1;

/// Octets de la pile `words` (du bas vers le sommet, peinte de
/// [`STACK_PAINT`]) atteints au moins une fois : du plus bas mot qui
/// n'est plus le motif jusqu'au sommet.
pub fn stack_depth(words: &[u64]) -> usize {
    words
        .iter()
        .position(|&w| w != STACK_PAINT)
        .map_or(0, |i| (words.len() - i) * 8)
}

// --- Vecteurs --------------------------------------------------------------

/// Vecteur de la minuterie de l'APIC local : 254, au-dessus de toute la
/// réserve des périphériques (33 à [`LAST_MSI_VECTOR`]) et des
/// interruptions entre processeurs (250 à 253). L'APIC livre d'abord le
/// vecteur en attente le plus haut (SDM vol. 3A, 13.8.3) : une tempête
/// sur un vecteur de périphérique, si continue soit-elle, ne retarde
/// jamais le battement, et l'ordonnanceur garde la main (relecture finale
/// du jalon 1.6, S1 ; 32 avant 0.6.6, la classe la plus basse).
pub const TIMER_VECTOR: u8 = 254;
/// Interruption de replanification entre processeurs (0.16.0) : un fil
/// vient d'entrer dans la file du cœur visé, ou un fil qui y tourne doit
/// finir ; le cœur entre dans le noyau et élit.
pub const RESCHEDULE_VECTOR: u8 = 251;
/// Demande d'invalidation de la TLB entre processeurs (0.16.0) : le cœur
/// visé vide sa TLB, quitte au besoin un espace qui meurt, et acquitte.
pub const SHOOTDOWN_VECTOR: u8 = 252;
/// Premier vecteur libre pour les interruptions MSI des jalons suivants.
pub const FIRST_FREE_VECTOR: u8 = 33;
/// Dernier vecteur libre (254 est la minuterie depuis 0.6.6).
pub const LAST_FREE_VECTOR: u8 = 253;
/// Dernier vecteur de la réserve MSI (`FIRST_FREE_VECTOR` à celui-ci) :
/// le dernier de la classe de priorité 14. Aucun vecteur attribué à un
/// périphérique n'est dans la classe de la minuterie (240 à 255) : le
/// noyau retient un vecteur qui se relève sans acquittement par la
/// priorité de tâche de l'APIC local, qui retient une classe entière et
/// les classes inférieures (0.6.13, relecture de 0.6.2 à 0.6.9, m5 ; 249
/// avant). 250 à 253 sont gardés pour les interruptions entre processeurs
/// du jalon 1.8, 254 est la minuterie.
pub const LAST_MSI_VECTOR: u8 = 239;
/// Vecteur des interruptions parasites de l'APIC local : ses quatre bits
/// bas sont à 1, comme l'exigent les P6 et Pentium (SDM vol. 3A, 13.9).
pub const SPURIOUS_VECTOR: u8 = 255;

/// Premier vecteur qu'un APIC peut livrer : 0 à 15 sont illégaux pour
/// lui, 16 à 31 ne le sont pas (SDM vol. 3A, 13.5.2).
pub const FIRST_APIC_VECTOR: u8 = 16;

/// Rôle d'un vecteur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VectorKind {
    /// 0 à 31, sans bit en service à l'APIC : exception du processeur.
    Exception,
    /// [`TIMER_VECTOR`] (254), en service à l'APIC : minuterie de l'APIC
    /// local.
    Timer,
    /// 255 sans bit en service : interruption parasite de l'APIC local.
    Spurious,
    /// [`RESCHEDULE_VECTOR`] en service : replanification demandée par un
    /// autre cœur.
    Reschedule,
    /// [`SHOOTDOWN_VECTOR`] en service : invalidation de la TLB demandée
    /// par un autre cœur.
    Shootdown,
    /// 33 à 253 (hors 251 et 252), en service à l'APIC : interruption d'un périphérique
    /// (MSI ou broche d'IOAPIC programmée par le détenteur d'un
    /// périphérique). Comptée et acquittée tant que `interrupt_bind` (1.6)
    /// ne la remet à personne.
    Device,
    /// En service à l'APIC, hors de la minuterie et de 33 à 253 : vecteur
    /// étranger (16 à 32, où il arrive sans code d'erreur, ou 255). Seul
    /// un périphérique dont le pilote a écrit lui-même la donnée MSI peut
    /// le lever ; il est compté et clos comme une interruption sans objet
    /// lié, jamais traité comme une faute (0.6.13, relecture de 0.6.2 à
    /// 0.6.9, s1 ; `Unexpected`, donc une panique, avant).
    Foreign,
    /// Tout le reste : vecteur 32 et plus hors service (`int` logiciel,
    /// minuterie avant la prise en main de l'APIC).
    Unexpected,
}

/// Rôle du vecteur `vector` ; `in_service` : son bit est à 1 dans le
/// registre ISR de l'APIC local (interruption acceptée, pas encore close ;
/// une exception ni une interruption parasite n'en mettent, SDM vol. 3A,
/// 13.8.4 et 13.9).
pub fn classify(vector: u8, in_service: bool) -> VectorKind {
    match (vector, in_service) {
        (TIMER_VECTOR, true) => VectorKind::Timer,
        (RESCHEDULE_VECTOR, true) => VectorKind::Reschedule,
        (SHOOTDOWN_VECTOR, true) => VectorKind::Shootdown,
        (SPURIOUS_VECTOR, false) => VectorKind::Spurious,
        (FIRST_FREE_VECTOR..=LAST_FREE_VECTOR, true) => VectorKind::Device,
        (v, true) if v >= FIRST_APIC_VECTOR => VectorKind::Foreign,
        (0..=31, _) => VectorKind::Exception,
        _ => VectorKind::Unexpected,
    }
}

/// Nombre de piles de secours (IST) : double faute, NMI, erreur machine.
pub const IST_STACKS: usize = 3;

/// Indice de la pile de secours (1 à 7 ; 0 = pas de changement de pile) de
/// la porte du vecteur `vector` : 1 pour la double faute, 2 pour la NMI,
/// 3 pour l'erreur machine. Ces trois-là peuvent survenir quand la pile
/// courante est inutilisable (débordement, NMI au milieu d'un changement de
/// pile).
pub const fn ist_index(vector: u8) -> u8 {
    match vector {
        DOUBLE_FAULT => 1,
        NMI => 2,
        MACHINE_CHECK => 3,
        _ => 0,
    }
}

// --- Descripteurs ----------------------------------------------------------

/// Sélecteur du code du noyau (entrée 1).
pub const KERNEL_CODE_SELECTOR: u16 = 0x08;
/// Sélecteur des données du noyau (entrée 2) : `SYSCALL` charge
/// `SS = STAR[47:32] + 8`, juste après le code du noyau.
pub const KERNEL_DATA_SELECTOR: u16 = 0x10;
/// Base des sélecteurs de `SYSRET` (`STAR[63:48]`), sans RPL : `SYSRET`
/// vers le mode 64 bits charge `SS = base + 8` et `CS = base + 16` ; voir
/// [`star`] pour le RPL.
pub const SYSRET_BASE_SELECTOR: u16 = 0x10;

/// Valeur du MSR `STAR` : `STAR[47:32]` = code du noyau (`SYSCALL`),
/// `STAR[63:48]` = [`SYSRET_BASE_SELECTOR`] avec le RPL 3. Intel force le
/// RPL 3 de CS et de SS au `SYSRET` ; AMD seulement celui de CS, et charge
/// `SS = STAR[63:48] + 8` tel quel : sans le RPL dans la base, le SS de
/// l'anneau 3 vaudrait `0x18` (RPL 0) sur AMD.
#[must_use]
pub const fn star() -> u64 {
    (KERNEL_CODE_SELECTOR as u64) << 32 | ((SYSRET_BASE_SELECTOR | 3) as u64) << 48
}
/// Sélecteur des données utilisateur (entrée 3), sans son RPL.
pub const USER_DATA_SELECTOR: u16 = 0x18;
/// Sélecteur du code utilisateur 64 bits (entrée 4), sans son RPL.
pub const USER_CODE_SELECTOR: u16 = 0x20;
/// Sélecteur du TSS (entrées 5 et 6 : un descripteur système de 16 octets).
pub const TSS_SELECTOR: u16 = 0x28;
/// Entrées de la GDT.
pub const GDT_ENTRIES: usize = 7;

/// Descripteur de segment plat (base 0, limite 0xFFFFF, granularité de
/// 4 Kio, présent, accédé) de niveau `dpl` : `type_bits` dans les bits 40
/// à 43, drapeaux `L`/`D` dans les bits 53 et 54.
const fn flat(type_bits: u64, dpl: u8, long: bool) -> u64 {
    let size = if long { 1 << 53 } else { 1 << 54 };
    0xFFFF                          // limite 15:0
        | (type_bits << 40)
        | (1 << 44)                 // S : code ou données
        | ((dpl as u64 & 3) << 45)
        | (1 << 47)                 // P
        | (0xF << 48)               // limite 19:16
        | size
        | (1 << 55) // G
}

/// Descripteur de code 64 bits (`L = 1`, `D = 0`), exécution et lecture,
/// accédé, de niveau `dpl`.
pub const fn code_descriptor(dpl: u8) -> u64 {
    flat(0xB, dpl, true)
}

/// Descripteur de données, lecture et écriture, accédé, de niveau `dpl`.
pub const fn data_descriptor(dpl: u8) -> u64 {
    flat(0x3, dpl, false)
}

/// Taille d'un [`Tss`] : sa limite est `TSS_SIZE - 1`.
pub const TSS_SIZE: usize = 104;

/// Descripteur du TSS (16 octets) : TSS 64 bits disponible (type 9),
/// présent, niveau 0, base `base`, limite `TSS_SIZE - 1` (SDM vol. 3A,
/// figure 10-4).
pub const fn tss_descriptor(base: u64) -> [u64; 2] {
    let limit = (TSS_SIZE - 1) as u64;
    let low = (limit & 0xFFFF)
        | ((base & 0xFF_FFFF) << 16)
        | (0x9 << 40)
        | (1 << 47)
        | (((limit >> 16) & 0xF) << 48)
        | (((base >> 24) & 0xFF) << 56);
    [low, base >> 32]
}

/// GDT du noyau, dans l'ordre qu'exigent `SYSCALL` et `SYSRET` : nul, code
/// et données du noyau, données puis code utilisateur, puis le TSS dont la
/// base est `tss_base`.
pub const fn gdt(tss_base: u64) -> [u64; GDT_ENTRIES] {
    let [tss_low, tss_high] = tss_descriptor(tss_base);
    [
        0,
        code_descriptor(0),
        data_descriptor(0),
        data_descriptor(3),
        code_descriptor(3),
        tss_low,
        tss_high,
    ]
}

/// TSS 64 bits (SDM vol. 3A, figure 10-11) : piles des niveaux 0 à 2,
/// piles de secours (IST1 à IST7), base de la carte des ports.
#[repr(C, packed(4))]
#[derive(Debug, Clone, Copy)]
pub struct Tss {
    reserved0: u32,
    /// `RSP0` à `RSP2`.
    pub rsp: [u64; 3],
    reserved1: u64,
    /// `IST1` à `IST7` : sommets (exclus) des piles de secours.
    pub ist: [u64; 7],
    reserved2: u64,
    reserved3: u16,
    /// Décalage de la carte des ports d'E/S depuis la base du TSS.
    pub iomap_base: u16,
}

const _: () = assert!(size_of::<Tss>() == TSS_SIZE);

impl Tss {
    /// TSS dont les piles de secours sont `ist`, sans pile de niveau 0 à 2
    /// (aucun passage du mode utilisateur au noyau avant le jalon 1.5) et
    /// sans carte des ports : sa base est la taille du TSS, au-delà de la
    /// limite du segment, si bien que tout accès aux ports hors du niveau 0
    /// est refusé.
    pub const fn new(ist: [u64; 7]) -> Self {
        Self {
            reserved0: 0,
            rsp: [0; 3],
            reserved1: 0,
            ist,
            reserved2: 0,
            reserved3: 0,
            iomap_base: TSS_SIZE as u16,
        }
    }
}

/// Type d'une porte d'interruption 64 bits : le processeur masque les
/// interruptions (`IF = 0`) à l'entrée.
const INTERRUPT_GATE: u64 = 0xE;

/// Porte d'interruption 64 bits (16 octets) vers `handler`, dans le
/// segment de code `selector`, niveau 0, présente, pile de secours `ist`
/// (0 : pas de changement de pile) — SDM vol. 3A, figure 7-8.
///
/// # Panics
///
/// Si `ist` dépasse 7 : le champ n'a que trois bits.
pub const fn interrupt_gate(handler: u64, selector: u16, ist: u8) -> [u64; 2] {
    assert!(ist <= 7, "IST index beyond 7");
    let low = (handler & 0xFFFF)
        | ((selector as u64) << 16)
        | ((ist as u64) << 32)
        | (INTERRUPT_GATE << 40)
        | (1 << 47)
        | (((handler >> 16) & 0xFFFF) << 48);
    [low, handler >> 32]
}

// --- Reprise d'un appel système ----------------------------------------------

/// Numéro de « vecteur » d'un cadre rangé par `syscall` (hors des 256
/// vrais vecteurs) : il décide de la sortie par `sysretq`. Un cadre qui le
/// garde peut voir son `rip` ou ses `rflags` réécrits (réveil d'un appel
/// bloquant) : la sortie contrôle `rip` (sinon `iretq`) et assainit
/// `rflags` ; elle ne rend ni `rcx` ni `r11`, que `syscall` écrase par
/// définition. Qui voudrait rendre ces deux registres (débogueur futur)
/// changerait le vecteur du cadre.
pub const SYSCALL_VECTOR: u64 = 256;

/// Longueur de l'instruction `syscall` (`0F 05`).
pub const SYSCALL_LENGTH: u64 = 2;

/// Adresse où reprendre un appel système à refaire (réception qui n'a pas
/// pu livrer l'appel le plus ancien) : l'instruction `syscall` elle-même,
/// juste avant `rip`. `None` si le cadre n'est pas celui d'une entrée par
/// `syscall` intacte : vecteur [`SYSCALL_VECTOR`], `rip` égal au `rcx`
/// rangé (le processeur y met l'adresse de retour, SDM vol. 2B,
/// SYSCALL), au-delà de la première instruction possible. Relecture
/// finale du jalon 1.6, S2 : la reprise ne suppose plus la forme de
/// l'entrée, elle la contrôle.
pub fn syscall_restart(f: &TrapFrame) -> Option<u64> {
    (f.vector == SYSCALL_VECTOR && f.rip == f.rcx && f.rip >= SYSCALL_LENGTH)
        .then(|| f.rip - SYSCALL_LENGTH)
}

#[cfg(test)]
extern crate std;
#[cfg(test)]
mod tests;
