//! APIC local du cœur 0 : mode x2APIC (registres par MSR) s'il est offert,
//! sinon xAPIC (page des registres projetée non cachable, non exécutable,
//! hors de la projection de la mémoire vive) ; adresse vérifiée contre la
//! MADT ; PIC 8259 hérité masqué ; vecteur parasite 255.

use core::sync::atomic::{AtomicU8, Ordering};

use silex_acpi::{AcpiTables, PhysicalMemory};
use silex_apic::{
    ApicMode, IA32_APIC_BASE, IA32_PAT, LVT_MASKED, PAT_UC, UNCACHED_PAT_INDEX, apic_base_address,
    apic_enabled, choose_mode, irr_bit, pat_entry, reg, spurious_register, with_x2apic, x2apic_msr,
};
use silex_boot_info::{KERNEL_BASE, PHYS_OFFSET};
use silex_paging::{PageFlags, PhysAddr, VirtAddr};
use silex_trap::SPURIOUS_VECTOR;
use silex_uart16550::PortIo;

use crate::layout::XAPIC_BASE;
use crate::port::X86Ports;
use crate::{cpu, physmap, takeover, vmm};

/// Aucun APIC configuré.
const MODE_NONE: u8 = 0;
const MODE_X2APIC: u8 = 1;
const MODE_XAPIC: u8 = 2;

/// Mode d'accès, fixé une fois par [`init`] ; lu par les gestionnaires
/// (fin d'interruption) sans verrou.
static MODE: AtomicU8 = AtomicU8::new(MODE_NONE);

/// Projection de la page des registres en mode xAPIC : inscriptible, non
/// exécutable, non cachable (`PCD` et `PWT` : entrée PAT3, vérifiée UC),
/// globale.
const XAPIC_FLAGS: PageFlags = PageFlags {
    writable: true,
    executable: false,
    user: false,
    global: true,
    uncached: true,
};

/// Lecture des tables ACPI par la projection physique, chaque plage
/// vérifiée projetée avant d'être lue.
struct PhysmapMemory;

impl PhysicalMemory for PhysmapMemory {
    fn read(&mut self, addr: u64, buf: &mut [u8]) -> bool {
        let len = buf.len() as u64;
        let Some(virt) = addr.checked_add(PHYS_OFFSET) else {
            return false;
        };
        if virt.checked_add(len).is_none_or(|end| end > KERNEL_BASE)
            || !physmap::is_mapped(takeover::active_root(), virt, len)
        {
            return false;
        }
        // SAFETY: `[virt, virt + len)` est dans la moitié de la projection
        // physique et chacune de ses pages est projetée dans les tables
        // actives (vérifié ci-dessus) : la copie ne peut pas fauter. Les
        // octets sont copiés tels quels dans `buf`, qui ne recouvre pas la
        // projection (pile ou données du noyau) ; tout motif est valide
        // pour des octets.
        unsafe { core::ptr::copy_nonoverlapping(virt as *const u8, buf.as_mut_ptr(), buf.len()) };
        true
    }
}

/// Masque les deux 8259 hérités (registre de masque, OCW1 : port impair,
/// 1 = masquée), qu'ils servent ou non : aucune de leurs lignes ne doit
/// atteindre le processeur. Ports 0x21 et 0xA1 : convention PC/AT.
pub fn mask_pic() {
    let mut ports = X86Ports;
    ports.write(0x21, 0xFF);
    ports.write(0xA1, 0xFF);
}

/// Configure l'APIC local : tables ACPI parcourues depuis la RSDP `rsdp`
/// (panique `acpi: <erreur>` sinon), mode choisi par CPUID, adresse de la
/// MADT comparée à `IA32_APIC_BASE`, x2APIC activé ou page xAPIC
/// projetée ; puis priorité 0, LINT0 masquée, APIC activé avec le vecteur
/// parasite. Rend le mode retenu.
pub fn init(rsdp: u64) -> ApicMode {
    let tables: AcpiTables =
        silex_acpi::walk(&mut PhysmapMemory, rsdp).unwrap_or_else(|e| panic!("acpi: {e}"));
    let leaf1 = cpu::cpuid(1);
    let mode = choose_mode(leaf1.ecx, leaf1.edx).unwrap_or_else(|| panic!("apic: no local APIC"));
    // SAFETY: `IA32_APIC_BASE` existe dès que CPUID annonce un APIC local
    // (vérifié par `choose_mode`) ; sa lecture est sans effet.
    let base = unsafe { cpu::rdmsr(IA32_APIC_BASE) };
    if !apic_enabled(base) {
        panic!("apic: disabled in IA32_APIC_BASE");
    }
    let madt = tables.madt.local_apic_address;
    if apic_base_address(base) != madt {
        panic!(
            "apic: MADT address {madt:#x} differs from IA32_APIC_BASE {:#x}",
            apic_base_address(base)
        );
    }
    match mode {
        ApicMode::X2Apic => {
            // SAFETY: CPUID annonce x2APIC ; passer de xAPIC activé à
            // x2APIC est une transition permise (SDM vol. 3A, 13.12.1 et 13.12.5),
            // l'adresse et le bit BSP sont gardés. Aucune interruption ne
            // peut être servie (masquées).
            unsafe { cpu::wrmsr(IA32_APIC_BASE, with_x2apic(base)) };
            MODE.store(MODE_X2APIC, Ordering::SeqCst);
        }
        ApicMode::XApic => {
            map_xapic(madt);
            MODE.store(MODE_XAPIC, Ordering::SeqCst);
        }
    }
    write(reg::TPR, 0);
    write(reg::LVT_LINT0, LVT_MASKED);
    write(reg::SVR, spurious_register(SPURIOUS_VECTOR));
    // Relecture : l'accès aux registres marche dans le mode retenu, et
    // l'APIC est activé avec le vecteur parasite.
    let svr = read(reg::SVR);
    if svr != spurious_register(SPURIOUS_VECTOR) {
        panic!("apic: spurious vector register reads {svr:#x}");
    }
    mode
}

/// Projette la page des registres xAPIC, à l'adresse physique `phys`, à
/// `XAPIC_BASE`, non cachable ; panique si l'entrée PAT que choisissent
/// `PCD` et `PWT` n'est pas UC (micrologiciel qui aurait changé la PAT).
fn map_xapic(phys: u64) {
    // SAFETY: `IA32_PAT` existe sur tout processeur x86_64 ; lecture sans
    // effet.
    let pat = unsafe { cpu::rdmsr(IA32_PAT) };
    if pat_entry(pat, UNCACHED_PAT_INDEX) != PAT_UC {
        panic!("apic: PAT entry {UNCACHED_PAT_INDEX} is not UC (IA32_PAT {pat:#x})");
    }
    let virt = VirtAddr::new(XAPIC_BASE).unwrap_or_else(|_| panic!("apic: non-canonical base"));
    vmm::map(virt, PhysAddr::new(phys), XAPIC_FLAGS)
        .unwrap_or_else(|e| panic!("apic: cannot map the xAPIC page: {e}"));
}

/// Lit le registre de décalage `offset`.
pub fn read(offset: u32) -> u32 {
    match MODE.load(Ordering::Relaxed) {
        // SAFETY: mode x2APIC activé par `init` ; `offset` est un registre
        // lisible de l'APIC, dont le MSR est `x2apic_msr(offset)`. Les
        // registres x2APIC font 32 bits : la troncature est voulue.
        MODE_X2APIC => unsafe { cpu::rdmsr(x2apic_msr(offset)) as u32 },
        // SAFETY: la page des registres est projetée à `XAPIC_BASE` (non
        // cachable) par `init` ; `offset` est le décalage d'un registre
        // aligné sur 16 octets, dans la page ; lecture de 32 bits alignée,
        // comme l'exige l'APIC.
        MODE_XAPIC => unsafe { ((XAPIC_BASE + u64::from(offset)) as *const u32).read_volatile() },
        _ => panic!("apic: not initialised"),
    }
}

/// Écrit `value` dans le registre de décalage `offset`. Ni verrou ni
/// allocation : appelée par le gestionnaire de la minuterie.
pub fn write(offset: u32, value: u32) {
    match MODE.load(Ordering::Relaxed) {
        // SAFETY: mode x2APIC activé par `init` ; `offset` est un registre
        // inscriptible, `value` une valeur que le noyau y écrit à dessein.
        MODE_X2APIC => unsafe { cpu::wrmsr(x2apic_msr(offset), u64::from(value)) },
        // SAFETY: voir `read` ; écriture de 32 bits alignée.
        MODE_XAPIC => unsafe {
            ((XAPIC_BASE + u64::from(offset)) as *mut u32).write_volatile(value);
        },
        _ => panic!("apic: not initialised"),
    }
}

/// Fin d'interruption : écrire 0 dans `EOI` (en x2APIC, toute autre valeur
/// est une faute).
pub fn end_of_interrupt() {
    write(reg::EOI, 0);
}

/// Vrai si une interruption du vecteur `vector` est acceptée par l'APIC et
/// pas encore servie (bit de l'IRR).
pub fn pending(vector: u8) -> bool {
    let (offset, mask) = irr_bit(vector);
    read(offset) & mask != 0
}
