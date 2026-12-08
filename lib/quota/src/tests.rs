extern crate std;

use std::vec::Vec;

use super::*;

#[test]
fn a_charge_beyond_the_free_part_is_refused_and_changes_nothing() {
    let mut a = Account::new(10);
    assert_eq!(a.charge(7), Ok(()));
    assert_eq!(a.free(), 3);
    assert_eq!(a.charge(4), Err(Error::QuotaExceeded));
    assert_eq!(
        a,
        Account {
            limit: 10,
            used: 7,
            reserved: 0
        }
    );
    assert_eq!(a.charge(3), Ok(()));
    assert_eq!(a.charge(1), Err(Error::QuotaExceeded));
    a.refund(10);
    assert_eq!(a.used, 0);
}

#[test]
fn a_child_limit_is_taken_from_the_free_part_and_given_back() {
    let mut parent = Account::new(10);
    parent.charge(4).unwrap();
    assert_eq!(parent.reserve_child(7), Err(Error::QuotaExceeded));
    assert_eq!(parent.reserve_child(6), Ok(()));
    assert_eq!(parent.free(), 0);
    assert_eq!(parent.charge(1), Err(Error::QuotaExceeded));
    parent.release_child(6);
    assert_eq!(parent.free(), 6);
}

#[test]
fn huge_values_never_overflow() {
    let mut a = Account::new(u64::MAX);
    a.charge(u64::MAX - 1).unwrap();
    assert_eq!(a.charge(u64::MAX), Err(Error::QuotaExceeded));
    assert_eq!(a.reserve_child(u64::MAX), Err(Error::QuotaExceeded));
    assert_eq!(a.reserve_child(1), Ok(()));
    assert!(a.is_consistent());
}

#[test]
#[should_panic(expected = "refund")]
fn refunding_more_than_was_charged_is_a_kernel_bug() {
    let mut a = Account::new(4);
    a.charge(1).unwrap();
    a.refund(2);
}

#[test]
#[should_panic(expected = "release")]
fn releasing_more_than_was_reserved_is_a_kernel_bug() {
    let mut a = Account::new(4);
    a.reserve_child(1).unwrap();
    a.release_child(2);
}

#[test]
fn the_kernel_reserve_counts_physmap_splits_user_views_and_processors() {
    // Une page par tranche de 2 Mio (arrondie au-dessus), 16 pour l'arbre
    // des vues utilisateur, 18 par processeur.
    assert_eq!(kernel_reserve(0, 0), 16);
    assert_eq!(kernel_reserve(1, 1), 1 + 16 + 18);
    assert_eq!(kernel_reserve(512, 1), 1 + 16 + 18);
    assert_eq!(kernel_reserve(513, 4), 2 + 16 + 72);
    assert_eq!(kernel_reserve(u64::MAX, u64::MAX), u64::MAX);
    assert_eq!(root_limit(1000, 35), 965);
    assert_eq!(root_limit(10, 35), 0);
}

/// Générateur déterministe (xorshift64), comme les tests de 1.2.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// Arbre de comptes modèle : chaque nœud garde son parent, sa vie, et le
/// total qu'il a lui-même débité (pour vérifier `used` indépendamment).
struct Node {
    account: Account,
    parent: Option<usize>,
    alive: bool,
    charged: u64,
}

fn check(tree: &[Node]) {
    for (i, n) in tree.iter().enumerate() {
        if !n.alive {
            continue;
        }
        assert!(n.account.is_consistent(), "compte {i}");
        assert_eq!(n.account.used, n.charged, "compte {i}");
        let children: u64 = tree
            .iter()
            .filter(|c| c.alive && c.parent == Some(i))
            .map(|c| c.account.limit)
            .sum();
        assert_eq!(n.account.reserved, children, "compte {i}");
    }
}

#[test]
fn random_operations_on_an_account_tree_keep_every_invariant() {
    // Moins de graines sous Miri, qui interprète chaque opération.
    let (seeds, steps): (u64, u32) = if cfg!(miri) { (1, 120) } else { (40, 400) };
    for seed in 1..=seeds {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut tree = Vec::from([Node {
            account: Account::new(1000),
            parent: None,
            alive: true,
            charged: 0,
        }]);
        for _ in 0..steps {
            let alive: Vec<usize> = (0..tree.len()).filter(|&i| tree[i].alive).collect();
            let i = alive[rng.below(alive.len() as u64) as usize];
            match rng.below(4) {
                0 => {
                    let n = rng.below(tree[i].account.free() + 3);
                    let before = tree[i].account;
                    match tree[i].account.charge(n) {
                        Ok(()) => tree[i].charged += n,
                        Err(e) => {
                            assert_eq!(e, Error::QuotaExceeded);
                            assert!(n > before.free());
                            assert_eq!(tree[i].account, before);
                        }
                    }
                }
                1 => {
                    let n = rng.below(tree[i].charged + 1);
                    tree[i].account.refund(n);
                    tree[i].charged -= n;
                }
                2 => {
                    let limit = rng.below(tree[i].account.free() + 3);
                    if tree[i].account.reserve_child(limit).is_ok() {
                        tree.push(Node {
                            account: Account::new(limit),
                            parent: Some(i),
                            alive: true,
                            charged: 0,
                        });
                    } else {
                        assert!(limit > tree[i].account.free());
                    }
                }
                _ => {
                    // Mort d'un compte : permise quand rien n'est débité et
                    // qu'aucun enfant ne vit ; sa limite revient au parent.
                    let leaf = !tree.iter().any(|c| c.alive && c.parent == Some(i));
                    if let (Some(p), 0, true) = (tree[i].parent, tree[i].charged, leaf) {
                        let limit = tree[i].account.limit;
                        tree[i].alive = false;
                        tree[p].account.release_child(limit);
                    }
                }
            }
            check(&tree);
        }
    }
}
