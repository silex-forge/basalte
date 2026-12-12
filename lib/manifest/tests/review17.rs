//! Preuve de la relecture indépendante de 0.6.2 à 0.6.9 (m2), reprise telle
//! quelle (rouge avant 0.6.14), suivie de ce que la somme saturée doit
//! rendre.
//! Un manifeste binaire que `Manifest::read` accepte (réserve à u64::MAX,
//! cinq quotas fixes de 2^62 pages : la somme saturée de `validate` passe)
//! fait déborder la somme non saturée de `rest_pages`.

use basalte_manifest::{HEADER_BYTES, MAGIC, Manifest, RECORD_BYTES, VERSION};

#[test]
fn rest_pages_overflows_on_a_manifest_that_read_accepts() {
    let n = 5;
    let mut b = vec![0u8; HEADER_BYTES + n * RECORD_BYTES];
    b[..8].copy_from_slice(&MAGIC);
    b[8..12].copy_from_slice(&VERSION.to_le_bytes());
    b[12..16].copy_from_slice(&(n as u32).to_le_bytes());
    b[16..24].copy_from_slice(&u64::MAX.to_le_bytes());
    for i in 0..n {
        let r = &mut b[HEADER_BYTES + i * RECORD_BYTES..][..RECORD_BYTES];
        r[0] = b'a' + i as u8;
        r[16] = b'x';
        r[56..64].copy_from_slice(&(1u64 << 62).to_le_bytes());
        r[64] = 1;
    }
    let m = Manifest::read(&b).expect("read accepte ce manifeste");
    let pages = std::panic::catch_unwind(|| m.rest_pages(1000));
    assert!(
        pages.is_ok(),
        "rest_pages panique (débordement) sur un manifeste accepté par read"
    );
}

/// m2, la suite : cinq quotas fixes dont la somme sature et un quota
/// `rest:100` ; la somme saturée dépasse tout compte, il ne reste rien à
/// partager, et la part `rest:` n'est pas calculée sur un total qui a
/// bouclé (2^62 × 4 = 0 modulo 2^64 : la part aurait été presque tout le
/// compte).
#[test]
fn a_saturated_fixed_sum_leaves_nothing_to_the_rest_quotas() {
    let n = 5;
    let mut b = vec![0u8; HEADER_BYTES + n * RECORD_BYTES];
    b[..8].copy_from_slice(&MAGIC);
    b[8..12].copy_from_slice(&VERSION.to_le_bytes());
    b[12..16].copy_from_slice(&(n as u32).to_le_bytes());
    b[16..24].copy_from_slice(&u64::MAX.to_le_bytes());
    for i in 0..n {
        let r = &mut b[HEADER_BYTES + i * RECORD_BYTES..][..RECORD_BYTES];
        r[0] = b'a' + i as u8;
        r[16] = b'x';
        let quota = if i == 4 { 1 << 63 | 100 } else { 1u64 << 62 };
        r[56..64].copy_from_slice(&quota.to_le_bytes());
        r[64] = 1;
    }
    let m = Manifest::read(&b).expect("read accepte ce manifeste");
    let pages = m.rest_pages(u64::MAX);
    assert!(pages.iter().all(|&p| p == 0), "{pages:?}");
}
