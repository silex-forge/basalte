//! Sonde du point de réception étiquetable (scénario `receive-tag`,
//! 0.14.0) : déclaré `receive+tag`, le service reçoit sur son propre point
//! de réception `RECEIVE`, `SEND`, `DUPLICATE` et `TRANSFER`, jamais
//! `MANAGE` ; il y étiquette des poignées dans l'espace `SERVER_TAG`, les
//! copie, et les révoque, mais ne peut ni révoquer hors de cet espace (les
//! clients qu'`init` lui a donnés) ni détruire le point de réception.
#![no_std]
#![no_main]
#![forbid(unsafe_op_in_unsafe_fn)]

use basalte_sys::start::{Cap, start_block};
use basalte_sys::{
    DUPLICATE_SET_TAG, Error, ObjectType, Rights, SERVER_TAG, debug_write, endpoint_revoke,
    handle_duplicate, handle_info, info_word, object_destroy, process_exit,
};

#[used]
static TEST_BUILD: [u8; 29] = *b"BASALTE-TEST-BUILD: tag-probe";

fn say(text: &[u8]) {
    if debug_write(text).is_err() {
        process_exit(1);
    }
}

fn fail(why: &[u8]) -> ! {
    say(b"tag: FAILED ");
    say(why);
    say(b"\n");
    process_exit(1)
}

fn check(ok: bool, why: &[u8]) {
    if !ok {
        fail(why);
    }
}

fn bits(r: Rights) -> u64 {
    u64::from(r.bits())
}

#[unsafe(no_mangle)]
extern "C" fn basalte_main(word: u64) -> ! {
    // SAFETY: ce processus est un service lancé par `init` (manifeste
    // `tag-probe.silex`), `word` est son mot de départ.
    let block = unsafe { start_block(word) }.unwrap_or_else(|_| fail(b"start block"));
    let recv = u64::from(
        block
            .handle(Cap::Receive)
            .unwrap_or_else(|| fail(b"no receive")),
    );
    let info = handle_info(recv, 0).unwrap_or_else(|_| fail(b"receive handle"));
    check(
        info.word == info_word(ObjectType::Endpoint, Rights::RECEIVE | Rights::TAGGED, true),
        b"rights of receive+tag",
    );
    say(b"tag: receive+tag gives RECEIVE, SEND, DUPLICATE, TRANSFER, never MANAGE\n");

    // Une poignée dérivée, étiquetée dans l'espace du serveur, et sa copie.
    let derived = handle_duplicate(
        recv,
        bits(Rights::SEND | Rights::DUPLICATE | Rights::TRANSFER),
        SERVER_TAG | 1,
        DUPLICATE_SET_TAG,
    )
    .unwrap_or_else(|_| fail(b"tagging refused"));
    let copy = handle_duplicate(derived, bits(Rights::SEND), 0, 0)
        .unwrap_or_else(|_| fail(b"copy of the derived handle"));
    check(
        handle_info(copy, recv).is_ok_and(|i| i.tag == SERVER_TAG | 1),
        b"tag of the copy",
    );
    say(b"tag: a handle tagged on its own endpoint, copied with its tag\n");

    // Hors de son espace, ou en détruisant : refusé.
    for (mask, value) in [(0, 0), (u64::MAX >> 1, 0), (SERVER_TAG, 0)] {
        check(
            endpoint_revoke(recv, mask, value) == Err(Error::AccessDenied),
            b"revoke beyond the server tags",
        );
    }
    check(
        object_destroy(recv) == Err(Error::AccessDenied),
        b"endpoint destroyed",
    );
    check(
        endpoint_revoke(recv, SERVER_TAG, SERVER_TAG) == Ok(2),
        b"revoke of its own tags",
    );
    check(
        handle_info(derived, 0).is_err() && handle_info(copy, 0).is_err(),
        b"revoked handle alive",
    );
    check(handle_info(recv, 0).is_ok(), b"receive handle lost");
    say(b"tag: its own tags revoked, never beyond them, the endpoint not destroyable\n");
    process_exit(0)
}
