use core::mem::{offset_of, size_of};
use std::string::ToString;

use super::*;

// --- Cadre de trappe -------------------------------------------------------

#[test]
fn the_trap_frame_is_the_pushed_registers_then_vector_error_and_cpu_frame() {
    // Ordre inverse des `push` du chemin commun : le dernier poussé (r15)
    // est à l'adresse la plus basse.
    let order = [
        offset_of!(TrapFrame, r15),
        offset_of!(TrapFrame, r14),
        offset_of!(TrapFrame, r13),
        offset_of!(TrapFrame, r12),
        offset_of!(TrapFrame, r11),
        offset_of!(TrapFrame, r10),
        offset_of!(TrapFrame, r9),
        offset_of!(TrapFrame, r8),
        offset_of!(TrapFrame, rbp),
        offset_of!(TrapFrame, rdi),
        offset_of!(TrapFrame, rsi),
        offset_of!(TrapFrame, rdx),
        offset_of!(TrapFrame, rcx),
        offset_of!(TrapFrame, rbx),
        offset_of!(TrapFrame, rax),
        offset_of!(TrapFrame, vector),
        offset_of!(TrapFrame, error_code),
        offset_of!(TrapFrame, rip),
        offset_of!(TrapFrame, cs),
        offset_of!(TrapFrame, rflags),
        offset_of!(TrapFrame, rsp),
        offset_of!(TrapFrame, ss),
    ];
    for (i, offset) in order.iter().enumerate() {
        assert_eq!(*offset, i * 8, "champ n° {i}");
    }
    assert_eq!(size_of::<TrapFrame>(), TRAP_FRAME_SIZE);
    assert_eq!(TRAP_FRAME_SIZE, 22 * 8);
    assert_eq!(SAVED_REGISTERS, 15);
    assert_eq!(offset_of!(TrapFrame, vector), SAVED_REGISTERS * 8);
}

#[test]
fn the_trap_frame_keeps_the_stack_aligned_for_the_call() {
    // Le processeur aligne la pile sur 16 octets avant d'empiler son cadre
    // (SDM vol. 3A, 7.14.2) ; cadre du processeur (5 mots) + code d'erreur
    // (réel ou fictif) = 48 octets, puis le vecteur et les 15 registres :
    // la pile est alignée sur 16 au moment de l'appel de `trap`.
    assert_eq!(TRAP_FRAME_SIZE % 16, 0);
}

// --- Exceptions ------------------------------------------------------------

#[test]
fn each_exception_has_its_name_and_mnemonic() {
    let expected: [(u8, &str, &str); 25] = [
        (0, "#DE", "divide error"),
        (1, "#DB", "debug exception"),
        (2, "NMI", "non-maskable interrupt"),
        (3, "#BP", "breakpoint"),
        (4, "#OF", "overflow"),
        (5, "#BR", "bound range exceeded"),
        (6, "#UD", "invalid opcode"),
        (7, "#NM", "device not available"),
        (8, "#DF", "double fault"),
        (9, "--", "coprocessor segment overrun"),
        (10, "#TS", "invalid TSS"),
        (11, "#NP", "segment not present"),
        (12, "#SS", "stack-segment fault"),
        (13, "#GP", "general protection fault"),
        (14, "#PF", "page fault"),
        (15, "--", "reserved exception"),
        (16, "#MF", "x87 floating-point error"),
        (17, "#AC", "alignment check"),
        (18, "#MC", "machine check"),
        (19, "#XM", "SIMD floating-point exception"),
        (20, "#VE", "virtualization exception"),
        (21, "#CP", "control protection exception"),
        // AMD APM vol. 2 (24593, rév. 3.38), tableau 8-1, 8.2.21 à 8.2.23.
        (28, "#HV", "hypervisor injection exception"),
        (29, "#VC", "VMM communication exception"),
        (30, "#SX", "security exception"),
    ];
    for (vector, mnemonic, name) in expected {
        let e = exception(vector).unwrap();
        assert_eq!((e.mnemonic, e.name), (mnemonic, name), "vecteur {vector}");
    }
}

#[test]
fn vectors_22_to_27_and_31_are_reserved_exceptions_and_32_up_are_not_exceptions() {
    for vector in (22..28).chain([31]) {
        let e = exception(vector).unwrap();
        assert_eq!(e.name, "reserved exception", "vecteur {vector}");
        assert!(!e.error_code, "vecteur {vector}");
    }
    for vector in 32..=255 {
        assert!(exception(vector).is_none(), "vecteur {vector}");
    }
}

#[test]
fn exactly_the_exceptions_of_the_sdm_push_an_error_code() {
    // SDM vol. 3A, tableau 7-1 : #DF, #TS, #NP, #SS, #GP, #PF, #AC, #CP ;
    // AMD APM vol. 2 (24593, rév. 3.38) : #VC (15.35.5, code égal au code
    // de #VMEXIT) et #SX (15.12.20) ; #HV sans code (15.36.16).
    let with_code = [8, 10, 11, 12, 13, 14, 17, 21, 29, 30];
    for vector in 0..=255u8 {
        assert_eq!(
            has_error_code(vector),
            with_code.contains(&vector),
            "vecteur {vector}"
        );
    }
    assert_eq!(ERROR_CODE_VECTORS, with_code);
}

#[test]
fn page_fault_error_bits_are_decoded() {
    let none = PageFaultError(0);
    assert!(!none.present() && !none.write() && !none.user());
    assert_eq!(none.to_string(), "not present, read, supervisor");

    assert_eq!(
        PageFaultError(0b10).to_string(),
        "not present, write, supervisor"
    );
    assert_eq!(
        PageFaultError(0b111).to_string(),
        "protection violation, write, user"
    );
    assert_eq!(
        PageFaultError(0b1_0001).to_string(),
        "protection violation, instruction fetch, supervisor"
    );
    assert_eq!(
        PageFaultError(0b1000).to_string(),
        "not present, read, supervisor, reserved bit"
    );
    assert_eq!(
        PageFaultError((1 << 5) | (1 << 6) | (1 << 7) | (1 << 15)).to_string(),
        "not present, read, supervisor, protection key, shadow stack, HLAT, SGX"
    );
    let all = PageFaultError(0x80ff);
    assert!(all.present() && all.write() && all.user());
    assert!(all.reserved_bit() && all.instruction_fetch() && all.protection_key());
    assert!(all.shadow_stack() && all.hlat() && all.sgx());
}

fn frame(vector: u64, error_code: u64, rip: u64) -> TrapFrame {
    TrapFrame {
        vector,
        error_code,
        rip,
        ..TrapFrame::default()
    }
}

#[test]
fn a_fault_is_described_by_name_rip_error_code_and_cr2() {
    let pf = frame(14, 0b10, 0xffff_ffff_8000_1234);
    assert_eq!(
        describe(&pf, 0xffff_ffff_d100_0000).to_string(),
        "page fault at rip 0xffffffff80001234, error 0x2 (not present, write, supervisor), \
         cr2 0xffffffffd1000000"
    );
    let de = frame(0, 0, 0xffff_ffff_8000_0010);
    assert_eq!(
        describe(&de, 0x1234).to_string(),
        "divide error at rip 0xffffffff80000010"
    );
    let gp = frame(13, 0x18, 0x10);
    assert_eq!(
        describe(&gp, 0).to_string(),
        "general protection fault at rip 0x10, error 0x18"
    );
    let df = frame(8, 0, 0x10);
    assert_eq!(
        describe(&df, 0).to_string(),
        "double fault at rip 0x10, error 0x0"
    );
}

#[test]
fn an_interrupt_that_is_no_exception_is_described_by_its_vector() {
    assert_eq!(
        describe(&frame(77, 0, 0x10), 0).to_string(),
        "unexpected interrupt (vector 77) at rip 0x10"
    );
}

#[test]
fn a_fault_on_the_stack_guard_page_is_a_stack_overflow() {
    let guard = 0xffff_ffff_bffe_f000;
    for vector in [PAGE_FAULT, DOUBLE_FAULT] {
        assert!(is_stack_overflow(vector, guard, guard));
        assert!(is_stack_overflow(vector, guard + 4095, guard));
        assert!(!is_stack_overflow(vector, guard + 4096, guard));
        assert!(!is_stack_overflow(vector, guard - 1, guard));
    }
    assert!(!is_stack_overflow(13, guard, guard));
    // Pas de débordement de l'arithmétique en haut de l'espace.
    assert!(!is_stack_overflow(PAGE_FAULT, 0, u64::MAX - 10));
}

// --- Vecteurs --------------------------------------------------------------

#[test]
fn a_vector_is_judged_with_the_apic_in_service_bit() {
    // Sans bit en service : exception de 0 à 31, interruption parasite
    // sur 255, inattendu ailleurs (32 compris : minuterie non armée ou
    // APIC pas encore pris en main, `int` logiciel).
    for v in 0..32 {
        assert_eq!(classify(v, false), VectorKind::Exception, "vecteur {v}");
    }
    for v in 32..=254 {
        assert_eq!(classify(v, false), VectorKind::Unexpected, "vecteur {v}");
    }
    assert_eq!(classify(255, false), VectorKind::Spurious);
    // En service à l'APIC : la minuterie sur 254 (32 avant 0.6.6) ; un
    // périphérique de 33 à 253 (servi : compté et acquitté, depuis
    // 0.4.66) ; partout ailleurs où l'APIC peut livrer, un vecteur
    // étranger (0.6.13, relecture s1) : un vecteur d'exception (16 à 31,
    // SDM vol. 3A, 13.5.2), 32, ou 255 (une interruption parasite ne met
    // aucun bit en service, 13.9). Un périphérique dont le pilote écrit
    // la donnée MSI peut viser n'importe lequel : le noyau le compte et
    // le clôt, il n'en fait plus une faute.
    assert_eq!(classify(254, true), VectorKind::Timer);
    // Interruptions entre processeurs (0.16.0) : replanification et
    // invalidation de la TLB, jamais un périphérique.
    assert_eq!((RESCHEDULE_VECTOR, SHOOTDOWN_VECTOR), (251, 252));
    assert_eq!(classify(251, true), VectorKind::Reschedule);
    assert_eq!(classify(252, true), VectorKind::Shootdown);
    assert_eq!(classify(251, false), VectorKind::Unexpected);
    assert_eq!(classify(252, false), VectorKind::Unexpected);
    for v in (33..=250).chain([253]) {
        assert_eq!(classify(v, true), VectorKind::Device, "vecteur {v}");
    }
    for v in (16..=32).chain([255]) {
        assert_eq!(classify(v, true), VectorKind::Foreign, "vecteur {v}");
    }
    // 0 à 15 : vecteurs illégaux pour l'APIC, jamais livrés.
    for v in 0..16 {
        assert_eq!(classify(v, true), VectorKind::Exception, "vecteur {v}");
    }
    assert_eq!((TIMER_VECTOR, SPURIOUS_VECTOR), (254, 255));
    // Vecteur 32, libre depuis 0.6.6 : comme tout vecteur hors réserve.
    assert_eq!(classify(32, true), VectorKind::Foreign);
    assert_eq!((FIRST_FREE_VECTOR, LAST_FREE_VECTOR), (33, 253));
    // MSI de 33 à 239 (249 avant 0.6.13) : aucun dans la classe de
    // priorité de la minuterie, pour que le noyau puisse retenir tout
    // vecteur attribué sans retenir les battements ; 250 à 253 gardés
    // pour les interruptions entre processeurs du jalon 1.8.
    assert_eq!((FIRST_FREE_VECTOR, LAST_MSI_VECTOR), (33, 239));
    const { assert!(LAST_MSI_VECTOR >> 4 < TIMER_VECTOR >> 4) };
    // Le vecteur parasite a ses quatre bits bas à 1 (exigence des P6 et
    // Pentium, SDM vol. 3A, 13.9 ; sans effet ailleurs).
    assert_eq!(SPURIOUS_VECTOR & 0x0f, 0x0f);
}

#[test]
fn double_fault_nmi_and_machine_check_have_their_own_stacks() {
    assert_eq!(ist_index(DOUBLE_FAULT), 1);
    assert_eq!(ist_index(NMI), 2);
    assert_eq!(ist_index(MACHINE_CHECK), 3);
    for v in 0..=255u8 {
        if ![DOUBLE_FAULT, NMI, MACHINE_CHECK].contains(&v) {
            assert_eq!(ist_index(v), 0, "vecteur {v}");
        }
    }
    assert_eq!(IST_STACKS, 3);
}

// --- Descripteurs ----------------------------------------------------------

#[test]
fn selectors_follow_the_order_syscall_and_sysret_require() {
    // SYSCALL : CS = STAR[47:32], SS = STAR[47:32] + 8 ; SYSRET (64 bits) :
    // SS = STAR[63:48] + 8, CS = STAR[63:48] + 16 (SDM vol. 2B).
    assert_eq!(KERNEL_CODE_SELECTOR, 0x08);
    assert_eq!(KERNEL_DATA_SELECTOR, KERNEL_CODE_SELECTOR + 8);
    assert_eq!(USER_DATA_SELECTOR, SYSRET_BASE_SELECTOR + 8);
    assert_eq!(USER_CODE_SELECTOR, SYSRET_BASE_SELECTOR + 16);
    assert_eq!(TSS_SELECTOR, 0x28);
    assert_eq!(GDT_ENTRIES, 7);
}

#[test]
fn star_gives_sysret_selectors_already_at_level_3() {
    // Intel force le RPL 3 de CS et de SS au `SYSRET` ; AMD ne le force que
    // pour CS et charge SS = STAR[63:48] + 8 tel quel : la base doit déjà
    // porter le RPL 3, sinon le SS de l'anneau 3 vaut 0x18 sur AMD.
    let value = star();
    assert_eq!(value & 0xFFFF_FFFF, 0);
    assert_eq!((value >> 32) as u16, KERNEL_CODE_SELECTOR);
    let base = (value >> 48) as u16;
    assert_eq!(base + 8, USER_DATA_SELECTOR | 3);
    assert_eq!((base + 16) | 3, USER_CODE_SELECTOR | 3);
}

#[test]
fn segment_descriptors_are_flat_64_bit_code_and_data() {
    // Code : type 0xB (exécution/lecture, accédé), S, P, L = 1, D = 0, G.
    assert_eq!(code_descriptor(0), 0x00AF_9B00_0000_FFFF);
    assert_eq!(data_descriptor(0), 0x00CF_9300_0000_FFFF);
    // Niveau 3 : DPL dans les bits 45 et 46.
    assert_eq!(code_descriptor(3), 0x00AF_FB00_0000_FFFF);
    assert_eq!(data_descriptor(3), 0x00CF_F300_0000_FFFF);
}

#[test]
fn the_gdt_holds_null_kernel_user_and_tss_in_that_order() {
    let base = 0xffff_ffff_8012_3456;
    let gdt = gdt(base);
    assert_eq!(gdt[0], 0);
    assert_eq!(gdt[1], code_descriptor(0));
    assert_eq!(gdt[2], data_descriptor(0));
    assert_eq!(gdt[3], data_descriptor(3));
    assert_eq!(gdt[4], code_descriptor(3));
    let [low, high] = tss_descriptor(base);
    assert_eq!((gdt[5], gdt[6]), (low, high));
}

#[test]
fn the_tss_descriptor_is_a_present_available_64_bit_tss() {
    let [low, high] = tss_descriptor(0x1122_3344_5566_7788);
    // Limite 103 (taille - 1), base 23:0, type 9, P, base 31:24 ; mot haut :
    // base 63:32, type du mot haut nul (SDM vol. 3A, figure 10-4).
    assert_eq!(low & 0xffff, 103);
    assert_eq!((low >> 16) & 0xff_ffff, 0x66_7788);
    assert_eq!((low >> 40) & 0xf, 0x9);
    assert_eq!((low >> 44) & 1, 0, "S nul : descripteur système");
    assert_eq!((low >> 45) & 3, 0, "DPL 0");
    assert_eq!((low >> 47) & 1, 1, "présent");
    assert_eq!((low >> 48) & 0xf, 0, "limite 19:16");
    assert_eq!((low >> 56) & 0xff, 0x55);
    assert_eq!(high, 0x1122_3344);
}

#[test]
fn the_tss_has_the_64_bit_layout() {
    // SDM vol. 3A, figure 10-11.
    assert_eq!(size_of::<Tss>(), 104);
    assert_eq!(offset_of!(Tss, rsp), 4);
    assert_eq!(offset_of!(Tss, ist), 36);
    assert_eq!(offset_of!(Tss, iomap_base), 102);
    let tss = Tss::new([1, 2, 3, 0, 0, 0, 0]);
    let ist = tss.ist;
    assert_eq!(ist, [1, 2, 3, 0, 0, 0, 0]);
    let rsp = tss.rsp;
    assert_eq!(rsp, [0; 3]);
    // Pas de carte des ports : la base est au-delà de la limite.
    let iomap = tss.iomap_base;
    assert_eq!(iomap, 104);
}

#[test]
fn an_interrupt_gate_points_to_its_handler_with_its_stack() {
    let handler = 0xffff_ffff_8001_2345_u64;
    let [low, high] = interrupt_gate(handler, KERNEL_CODE_SELECTOR, 2);
    // SDM vol. 3A, figure 7-8.
    assert_eq!(low & 0xffff, 0x2345);
    assert_eq!((low >> 16) & 0xffff, u64::from(KERNEL_CODE_SELECTOR));
    assert_eq!((low >> 32) & 0x7, 2, "IST");
    assert_eq!((low >> 35) & 0x1f, 0);
    assert_eq!((low >> 40) & 0xf, 0xE, "porte d'interruption 64 bits");
    assert_eq!((low >> 44) & 1, 0);
    assert_eq!((low >> 45) & 3, 0, "DPL 0");
    assert_eq!((low >> 47) & 1, 1, "présente");
    assert_eq!((low >> 48) & 0xffff, 0x8001);
    assert_eq!(high, 0xffff_ffff);
    // Le champ IST n'a que trois bits : un indice au-delà de 7 est refusé
    // plutôt que tronqué en silence.
    assert!(std::panic::catch_unwind(|| interrupt_gate(0, 8, 8)).is_err());
}

/// S2 : la reprise d'un appel exige un cadre de `syscall` intact.
#[test]
fn a_call_is_redone_only_from_an_intact_syscall_frame() {
    let syscall = TrapFrame {
        vector: SYSCALL_VECTOR,
        rip: 0x40_1002,
        rcx: 0x40_1002,
        ..TrapFrame::default()
    };
    assert_eq!(syscall_restart(&syscall), Some(0x40_1000));
    // Entrée par une interruption ou une exception : pas de `syscall`
    // à refaire.
    for vector in [13, 32, 33, 255] {
        let f = TrapFrame { vector, ..syscall };
        assert_eq!(syscall_restart(&f), None, "vecteur {vector}");
    }
    // `rip` réécrit depuis l'entrée (réveil, sonde) : refusé.
    let moved = TrapFrame {
        rip: 0x40_2000,
        ..syscall
    };
    assert_eq!(syscall_restart(&moved), None);
    // Pas d'instruction avant l'adresse 2.
    let low = TrapFrame {
        rip: 1,
        rcx: 1,
        ..syscall
    };
    assert_eq!(syscall_restart(&low), None);
    let edge = TrapFrame {
        rip: 2,
        rcx: 2,
        ..syscall
    };
    assert_eq!(syscall_restart(&edge), Some(0));
    assert_eq!((SYSCALL_VECTOR, SYSCALL_LENGTH), (256, 2));
}

/// S1 : la minuterie passe avant tout périphérique. L'APIC livre le
/// vecteur en attente le plus haut, et une classe de priorité (vecteur
/// / 16) au moins égale à celle de tout vecteur de la réserve : aucun
/// vecteur de périphérique, en attente ou en service, ne la retient.
#[test]
fn the_timer_outranks_every_device_vector() {
    for v in FIRST_FREE_VECTOR..=LAST_MSI_VECTOR {
        assert!(TIMER_VECTOR > v, "vecteur {v}");
        assert!(TIMER_VECTOR >> 4 > v >> 4, "classe du vecteur {v}");
        assert_eq!(classify(v, true), VectorKind::Device, "vecteur {v}");
    }
    assert_eq!(classify(TIMER_VECTOR, true), VectorKind::Timer);
    assert_eq!(classify(TIMER_VECTOR, false), VectorKind::Unexpected);
}

/// Pile peinte (0.17.2) : la profondeur atteinte est la distance entre
/// le sommet et le mot peint le plus bas qui a été écrit.
#[test]
fn stack_depth_counts_from_the_lowest_overwritten_word() {
    let p = STACK_PAINT;
    // Rien d'écrit sous la peinture : aucune profondeur.
    assert_eq!(stack_depth(&[p, p, p, p]), 0);
    // Le mot 1 a été écrit, puis repeint par hasard au-dessus : compte
    // depuis le plus bas mot écrit, jusqu'au sommet.
    assert_eq!(stack_depth(&[p, 7, p, p]), 3 * 8);
    assert_eq!(stack_depth(&[0, p, p, p]), 4 * 8);
    assert_eq!(stack_depth(&[]), 0);
}

/// 0.25.0 : la garde d'une pile parmi `count`, régulièrement espacées.
#[test]
fn a_guard_among_evenly_spaced_stacks_names_its_stack() {
    let (base, stride) = (0xFFFF_FFFF_E800_0000u64, 65 * 4096);
    assert_eq!(
        overflowed_stack(PAGE_FAULT, base, base, stride, 64),
        Some(0)
    );
    assert_eq!(
        overflowed_stack(DOUBLE_FAULT, base + 4095, base, stride, 64),
        Some(0)
    );
    assert_eq!(
        overflowed_stack(DOUBLE_FAULT, base + 4096, base, stride, 64),
        None
    );
    assert_eq!(
        overflowed_stack(PAGE_FAULT, base + 3 * stride + 8, base, stride, 64),
        Some(3)
    );
    assert_eq!(
        overflowed_stack(PAGE_FAULT, base + 63 * stride, base, stride, 64),
        Some(63)
    );
    assert_eq!(
        overflowed_stack(PAGE_FAULT, base + 64 * stride, base, stride, 64),
        None
    );
    assert_eq!(
        overflowed_stack(PAGE_FAULT, base - 1, base, stride, 64),
        None
    );
    // Une autre trappe n'est jamais un débordement.
    assert_eq!(overflowed_stack(13, base, base, stride, 64), None);
}
