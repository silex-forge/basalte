extern crate std;

use std::vec::Vec;

use super::*;

#[test]
fn system_call_numbers_are_the_frozen_table() {
    let table: &[(u64, &str)] = &[
        (1, "handle_close"),
        (2, "handle_duplicate"),
        (3, "handle_info"),
        (4, "object_destroy"),
        (10, "memory_create"),
        (11, "memory_derive"),
        (12, "memory_map"),
        (13, "memory_unmap"),
        (14, "memory_protect"),
        (15, "memory_physical"),
        (20, "process_create"),
        (21, "process_grant"),
        (22, "process_start"),
        (23, "process_exit"),
        (24, "process_kill"),
        (25, "process_status"),
        (26, "process_set_budget"),
        (27, "process_set_cpus"),
        (28, "thread_create"),
        (29, "thread_set_tls"),
        (30, "thread_exit"),
        (31, "thread_yield"),
        (32, "thread_set_fault_handler"),
        (40, "endpoint_create"),
        (41, "endpoint_revoke"),
        (42, "call"),
        (43, "receive"),
        (44, "reply"),
        (45, "reply_receive"),
        (50, "notification_create"),
        (51, "notification_bind"),
        (52, "notify"),
        (53, "wait"),
        (55, "futex_wait"),
        (56, "futex_wake"),
        (60, "interrupt_create"),
        (61, "interrupt_bind"),
        (62, "interrupt_ack"),
        (63, "interrupt_msi_message"),
        (64, "interrupt_create_line"),
        (65, "ioports_derive"),
        (66, "ioports_read"),
        (67, "ioports_write"),
        (70, "clock_now"),
        (71, "system_stats"),
        (72, "debug_write"),
        (73, "interrupt_trigger"),
        (74, "log_create"),
        (75, "log_write"),
        (76, "system_power"),
        (77, "system_info"),
    ];
    assert_eq!(Syscall::ALL.len(), table.len());
    for (call, (number, name)) in Syscall::ALL.iter().zip(table) {
        assert_eq!(call.number(), *number, "{name}");
        assert_eq!(call.name(), *name);
        assert_eq!(Syscall::from_number(*number), Some(*call));
    }
    // Un numéro vide de la table n'est jamais un appel.
    for number in 0..100u64 {
        if !table.iter().any(|(n, _)| *n == number) {
            assert_eq!(Syscall::from_number(number), None, "{number}");
        }
    }
    assert_eq!(Syscall::from_number(u64::MAX), None);
    // Les appels de développement restent séparés.
    let development = Syscall::ALL.iter().filter(|c| c.development_only()).count();
    assert_eq!((Syscall::ALL.len() - development, development), (49, 2));
}

#[test]
fn error_codes_are_the_frozen_table() {
    let table = [
        (Error::InvalidHandle, 1),
        (Error::WrongType, 2),
        (Error::AccessDenied, 3),
        (Error::InvalidArgument, 4),
        (Error::BadAddress, 5),
        (Error::QuotaExceeded, 6),
        (Error::OutOfMemory, 7),
        (Error::TimedOut, 8),
        (Error::PeerClosed, 9),
        (Error::WouldBlock, 10),
        (Error::BadState, 11),
        (Error::TableFull, 12),
        (Error::NotSupported, 13),
        (Error::Busy, 14),
        (Error::Exhausted, 15),
        (Error::UnknownSyscall, 16),
    ];
    assert_eq!(SUCCESS, 0);
    for (error, code) in table {
        assert_eq!(error.code(), code);
        assert_eq!(Error::from_code(code), Some(error));
    }
    assert_eq!(Error::from_code(0), None);
    assert_eq!(Error::from_code(17), None);
}

#[test]
fn object_types_are_numbered_one_to_nine() {
    let all = [
        ObjectType::Process,
        ObjectType::Thread,
        ObjectType::Memory,
        ObjectType::Endpoint,
        ObjectType::Notification,
        ObjectType::Interrupt,
        ObjectType::IoPorts,
        ObjectType::Log,
        ObjectType::Power,
    ];
    for (i, ty) in all.iter().enumerate() {
        assert_eq!(*ty as u8, i as u8 + 1);
        assert_eq!(ObjectType::from_u8(i as u8 + 1), Some(*ty));
    }
    assert_eq!(ObjectType::from_u8(0), None);
    assert_eq!(ObjectType::from_u8(10), None);
}

#[test]
fn rights_bits_are_the_frozen_table() {
    let bits = [
        Rights::READ,
        Rights::WRITE,
        Rights::EXECUTE,
        Rights::MAP,
        Rights::SEND,
        Rights::RECEIVE,
        Rights::DUPLICATE,
        Rights::TRANSFER,
        Rights::MANAGE,
        Rights::DMA,
    ];
    for (bit, right) in bits.iter().enumerate() {
        assert_eq!(right.bits(), 1 << bit);
    }
    assert_eq!(Rights::from_bits(1 << 10), None);
    assert_eq!(Rights::from_bits(0x3FF), Some(Rights::ALL));
}

#[test]
fn each_type_accepts_only_the_rights_that_mean_something_for_it() {
    use ObjectType::*;
    let r = |list: &[Rights]| list.iter().fold(Rights::NONE, |a, b| a | *b);
    let common = r(&[Rights::DUPLICATE, Rights::TRANSFER, Rights::MANAGE]);
    assert_eq!(
        Rights::valid_for(Process),
        common | Rights::READ | Rights::MAP
    );
    assert_eq!(Rights::valid_for(Thread), common | Rights::READ);
    assert_eq!(
        Rights::valid_for(Memory),
        common
            | r(&[
                Rights::READ,
                Rights::WRITE,
                Rights::EXECUTE,
                Rights::MAP,
                Rights::DMA
            ])
    );
    assert_eq!(
        Rights::valid_for(Endpoint),
        common | Rights::SEND | Rights::RECEIVE
    );
    assert_eq!(
        Rights::valid_for(Notification),
        common | Rights::SEND | Rights::RECEIVE
    );
    assert_eq!(
        Rights::valid_for(Interrupt),
        common | Rights::READ | Rights::RECEIVE
    );
    assert_eq!(
        Rights::valid_for(IoPorts),
        common | Rights::READ | Rights::WRITE
    );
    // Le créateur reçoit tout ce qui a un sens, sauf `DMA` (arène seule).
    for ty in [
        Process,
        Thread,
        Memory,
        Endpoint,
        Notification,
        Interrupt,
        IoPorts,
    ] {
        assert!(!Rights::for_creator(ty).contains(Rights::DMA));
        assert!(Rights::for_creator(ty).is_subset_of(Rights::valid_for(ty)));
        assert_eq!(
            Rights::for_creator(ty) | (Rights::valid_for(ty) & Rights::DMA),
            Rights::valid_for(ty)
        );
    }
    // Indice 1 de chaque table : le processus lui-même, `READ` et `MAP`.
    assert_eq!(Rights::SELF_PROCESS, Rights::READ | Rights::MAP);
}

#[test]
fn subset_and_union_behave_as_sets() {
    let a = Rights::READ | Rights::MAP;
    assert!(Rights::READ.is_subset_of(a));
    assert!(a.is_subset_of(a));
    assert!(!(a | Rights::WRITE).is_subset_of(a));
    assert!(Rights::NONE.is_subset_of(Rights::NONE));
    assert!(a.contains(Rights::MAP));
    assert!(!a.contains(Rights::MAP | Rights::WRITE));
    assert_eq!(a & Rights::MAP, Rights::MAP);
    assert_eq!(a.without(Rights::MAP), Rights::READ);
    assert_eq!(a.without(Rights::WRITE), a);
    assert_eq!(Rights::READ.union(Rights::MAP), a);
}

#[test]
fn a_handle_packs_a_15_bit_index_and_a_17_bit_generation() {
    let h = Handle::new(1, 0).unwrap();
    assert_eq!(h.raw(), 1);
    let h = Handle::new(MAX_HANDLE_INDEX, MAX_GENERATION).unwrap();
    assert_eq!(h.raw(), u32::MAX);
    assert_eq!((h.index(), h.generation()), (32_767, (1 << 17) - 1));
    let h = Handle::new(5, 3).unwrap();
    assert_eq!(h.raw(), 5 | (3 << 15));
    assert_eq!(Handle::from_raw(h.raw()), Some(h));
    // L'indice 0 n'est jamais valide ; hors bornes : refusé.
    assert_eq!(Handle::new(0, 0), None);
    assert_eq!(Handle::new(MAX_HANDLE_INDEX + 1, 0), None);
    assert_eq!(Handle::new(1, MAX_GENERATION + 1), None);
    assert_eq!(Handle::from_raw(0), None);
    assert_eq!(Handle::from_raw(3 << 15), None);
    // Une valeur venue d'un registre de 64 bits : le haut doit être nul.
    assert_eq!(Handle::from_register(1 << 32 | 1), None);
    assert_eq!(Handle::from_register(7), Handle::new(7, 0));
}

#[test]
fn handle_info_word_places_type_rights_and_flags() {
    let word = info_word(ObjectType::Endpoint, Rights::SEND | Rights::DUPLICATE, true);
    assert_eq!(word & 0xFF, 4);
    assert_eq!(
        (word >> 8) & 0xFFFF,
        u64::from((Rights::SEND | Rights::DUPLICATE).bits())
    );
    assert_eq!(word >> 24, 1);
    assert_eq!(word & INFO_TAG_HIDDEN, INFO_TAG_HIDDEN);
    assert_eq!(info_word(ObjectType::Memory, Rights::NONE, false) >> 24, 0);
}

#[test]
fn message_layout_is_frozen() {
    assert_eq!(MESSAGE_MAX_BYTES, 256);
    assert_eq!(MESSAGE_MAX_HANDLES, 4);
    let info = message_info(256, 4, 0xDEAD_BEEF, true);
    assert_eq!(info & 0x1FF, 256);
    assert_eq!((info >> 9) & 7, 4);
    assert_eq!(info & INFO_DEADLINE, 1 << 12);
    assert_eq!(INFO_NOTIFICATION, 1 << 13);
    assert_eq!((info >> 16) & 0xFFFF_FFFF, 0xDEAD_BEEF);
    assert_eq!(info >> 48, 0);
    assert_eq!(
        [
            BUFFER_DATA,
            BUFFER_HANDLES,
            BUFFER_RIGHTS,
            BUFFER_DEADLINE,
            BUFFER_ACCEPT,
            BUFFER_RUNTIME
        ],
        [0, 256, 272, 280, 288, 296]
    );
}

/// Règle de compatibilité (0.6.26, exigence QB-12 de Quartz) : la
/// révision de l'interface ne change que par une rupture. Qui modifie
/// l'une des tables figées de ce fichier — au lieu d'y ajouter — doit
/// augmenter `ABI_REVISION` et corriger ce test dans le même commit.
#[test]
fn the_abi_revision_changes_only_with_a_break() {
    assert_eq!(ABI_REVISION, 1);
    assert_eq!(PROCESS_SUPERVISOR, 0x100);
}

#[test]
fn init_capability_indices_and_exit_codes_are_frozen() {
    let indices: Vec<u32> = [
        INIT_SELF,
        INIT_DEVICE_ROOT,
        INIT_DMA_ARENA,
        INIT_FRAMEBUFFER,
        INIT_INTERRUPT_ROOT,
        INIT_BOOT_IMAGE,
        INIT_ACPI_TABLES,
        INIT_KERNEL_LOG,
        INIT_IOPORTS_ROOT,
        INIT_LOG_ROOT,
        INIT_POWER,
        INIT_SMBIOS_TABLES,
    ]
    .to_vec();
    assert_eq!(indices, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
    // 0.7.14 : les deux demandes de `system_power`, et le seul droit qui
    // les ouvre.
    assert_eq!((POWER_OFF, POWER_REBOOT), (0, 1));
    assert_eq!(
        Rights::valid_for(ObjectType::Power),
        Rights::MANAGE | Rights::DUPLICATE | Rights::TRANSFER
    );
    assert_eq!(
        [
            EXIT_SUCCESS,
            EXIT_FAILURE,
            EXIT_PANIC,
            EXIT_OUT_OF_MEMORY,
            EXIT_KILLED,
            EXIT_FAULT
        ],
        [0, 1, 0xFFFF_FF01, 0xFFFF_FF02, 0xFFFF_FF03, 0xFFFF_FF04]
    );
}

#[test]
fn memory_access_cache_and_flag_values_are_frozen() {
    assert_eq!((ACCESS_READ, ACCESS_WRITE, ACCESS_EXECUTE), (1, 2, 4));
    assert_eq!((CACHE_UNCACHED, CACHE_WRITE_COMBINING), (0, 1));
    assert_eq!(DUPLICATE_SET_TAG, 1);
    assert_eq!(
        [BAND_KERNEL, BAND_SERVICES, BAND_SESSION, BAND_APPLICATIONS],
        [0, 1, 2, 3]
    );
    assert_eq!(USER_START, 0x1_0000);
    assert_eq!(USER_END, 0x0000_7FFF_FFFF_F000);
}

#[test]
fn index_clamp_keeps_an_index_below_the_length() {
    let c = Arithmetic;
    assert_eq!(c.clamp(0, 1), Some(0));
    assert_eq!(c.clamp(5, 80), Some(5));
    assert_eq!(c.clamp(79, 80), Some(79));
}

#[test]
fn index_clamp_refuses_an_index_at_or_beyond_the_length() {
    let c = Arithmetic;
    assert_eq!(c.clamp(80, 80), None);
    assert_eq!(c.clamp(0, 0), None);
    assert_eq!(c.clamp(usize::MAX, 80), None);
    assert_eq!(c.clamp(usize::MAX, usize::MAX), None);
    assert_eq!(c.clamp(usize::MAX - 1, usize::MAX), Some(usize::MAX - 1));
}

#[test]
fn the_mask_is_all_ones_below_and_zero_at_or_above() {
    assert_eq!(mask(3, 4), usize::MAX);
    assert_eq!(mask(4, 4), 0);
    assert_eq!(mask(usize::MAX, 4), 0);
    assert_eq!(mask(0, 0), 0);
}

/// Mutations de la clôture de 0.7.16 : la borne d'une poignée passée dans
/// un registre, les droits d'une poignée étiquetée, la lecture d'une
/// description de fil.
#[test]
fn a_register_holds_a_handle_up_to_32_bits_inclusive() {
    let top = Handle::from_register(u64::from(u32::MAX));
    assert!(top.is_some());
    assert_eq!(top, Handle::from_raw(u32::MAX));
    assert_eq!(Handle::from_register(1 << 32), None);
}

#[test]
fn a_tagged_handle_keeps_send_duplicate_and_transfer() {
    assert_eq!(Rights::TAGGED.bits(), 0x10 | 0x40 | 0x80);
    assert_eq!(Rights::SELF_PROCESS.bits(), 0x01 | 0x08);
}

#[test]
fn a_thread_spec_is_read_from_eight_little_endian_words() {
    let mut bytes = [0u8; ThreadSpec::BYTES];
    for (i, chunk) in bytes.chunks_mut(8).enumerate() {
        chunk.copy_from_slice(&(0x1111_0000_0000_0001u64 * (i as u64 + 1)).to_le_bytes());
    }
    let word = |i: u64| 0x1111_0000_0000_0001u64 * i;
    assert_eq!(
        ThreadSpec::from_bytes(&bytes),
        ThreadSpec {
            version: word(1),
            entry: word(2),
            stack: word(3),
            fs_base: word(4),
            arg: word(5),
            handles: word(6),
            message_page: word(7),
            end_bits: word(8),
        }
    );
}
