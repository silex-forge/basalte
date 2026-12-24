extern crate std;

use super::*;

#[test]
fn a_range_inside_the_user_half_is_valid() {
    assert_eq!(user_range(USER_MIN, 4096), Some(USER_MIN + 4096));
    assert_eq!(user_range(USER_TOP - 8, 8), Some(USER_TOP));
    assert_eq!(user_range(0x40_0123, 3), Some(0x40_0126));
}

#[test]
fn an_empty_range_is_valid_anywhere_inside_the_bounds() {
    assert_eq!(user_range(USER_MIN, 0), Some(USER_MIN));
    assert_eq!(user_range(USER_TOP, 0), Some(USER_TOP));
    assert_eq!(user_range(USER_MIN - 1, 0), None);
    assert_eq!(user_range(USER_TOP + 1, 0), None);
}

#[test]
fn a_range_below_the_first_64_kib_is_refused() {
    assert_eq!(user_range(0, 1), None);
    assert_eq!(user_range(USER_MIN - 1, 1), None);
    assert_eq!(user_range(USER_MIN - 1, 2), None);
}

#[test]
fn a_range_crossing_user_top_is_refused() {
    assert_eq!(user_range(USER_TOP - 8, 9), None);
    assert_eq!(user_range(USER_TOP, 1), None);
    // La moitié haute, et les adresses non canoniques.
    assert_eq!(user_range(0xFFFF_8000_0000_0000, 8), None);
    assert_eq!(user_range(0x0000_8000_0000_0000, 8), None);
}

#[test]
fn an_overflowing_range_is_refused() {
    assert_eq!(user_range(USER_MIN, u64::MAX), None);
    assert_eq!(user_range(u64::MAX, 2), None);
    assert_eq!(user_range(USER_TOP - 1, u64::MAX), None);
}

#[test]
fn the_bounds_are_those_of_the_abi() {
    assert_eq!(USER_MIN, 0x1_0000);
    assert_eq!(USER_TOP, 0x0000_7FFF_FFFF_F000);
}

#[test]
fn user_addresses_are_inside_the_bounds() {
    assert!(is_user_address(USER_MIN));
    assert!(is_user_address(USER_TOP - 1));
    assert!(!is_user_address(USER_TOP));
    assert!(!is_user_address(USER_MIN - 1));
    assert!(!is_user_address(0xFFFF_FFFF_8000_0000));
}

// ---- Table triée des projections (jalon 1.5, tâche 5) ----

#[test]
fn lower_bound_finds_the_first_key_not_below() {
    let keys = [0x1_0000u64, 0x2_0000, 0x5_0000, 0x9_0000];
    let at = |i: usize| keys[i];
    assert_eq!(lower_bound(4, 0, at), 0);
    assert_eq!(lower_bound(4, 0x1_0000, at), 0);
    assert_eq!(lower_bound(4, 0x1_0001, at), 1);
    assert_eq!(lower_bound(4, 0x5_0000, at), 2);
    assert_eq!(lower_bound(4, 0x8_0000, at), 3);
    assert_eq!(lower_bound(4, u64::MAX, at), 4);
    assert_eq!(lower_bound(0, 7, |_| unreachable!()), 0);
}

#[test]
fn a_search_among_max_mappings_takes_at_most_13_comparisons() {
    // 4 097 réponses possibles (avant la première, …, après la dernière) :
    // ⌈log2(4097)⌉ = 13 comparaisons au moins dans le pire cas.
    assert_eq!(MAX_MAPPINGS, 4096);
    let n = MAX_MAPPINGS as usize;
    for key in [0, 1, 4095 * 2, 4096 * 2 + 1, 2 * 2047 + 1, u64::MAX] {
        let mut comparisons = 0;
        let i = lower_bound(n, key, |i| {
            comparisons += 1;
            i as u64 * 2
        });
        assert!(comparisons <= 13, "{comparisons} comparaisons pour {key}");
        assert_eq!(i, (key.div_ceil(2) as usize).min(n));
    }
}

// ---- PCID (jalon 1.5, tâche 3) ----

#[test]
fn a_space_gets_a_pcid_once_and_keeps_it_while_in_the_cache() {
    let mut c = PcidCache::new();
    assert_eq!(
        c.assign(0x1000),
        Pcid {
            pcid: 1,
            fresh: true
        }
    );
    assert_eq!(
        c.assign(0x3000),
        Pcid {
            pcid: 2,
            fresh: true
        }
    );
    assert_eq!(
        c.assign(0x1000),
        Pcid {
            pcid: 1,
            fresh: false
        }
    );
}

#[test]
fn the_least_recently_used_slot_is_taken_back() {
    let mut c = PcidCache::new();
    for i in 0..PCID_SLOTS as u64 {
        assert_eq!(c.assign(0x10_0000 + i * 0x2000).pcid, i as u16 + 1);
    }
    // La première est reprise récemment : la deuxième est la plus ancienne.
    assert!(!c.assign(0x10_0000).fresh);
    let taken = c.assign(0x99_0000);
    assert_eq!(
        taken,
        Pcid {
            pcid: 2,
            fresh: true
        }
    );
    assert!(c.assign(0x10_2000).fresh);
}

#[test]
fn an_invalidated_space_is_fresh_again() {
    let mut c = PcidCache::new();
    c.assign(0x1000);
    c.invalidate(0x1000);
    assert!(c.assign(0x1000).fresh);
    // Invalider un espace absent ne change rien.
    c.invalidate(0x5000);
    assert!(!c.assign(0x1000).fresh);
}

#[test]
fn the_user_view_of_a_fresh_slot_is_flushed_once() {
    let mut c = PcidCache::new();
    assert_eq!(c.user_view(0x1000), None);
    c.assign(0x1000);
    assert_eq!(
        c.user_view(0x1000),
        Some(Pcid {
            pcid: 1,
            fresh: true
        })
    );
    assert_eq!(
        c.user_view(0x1000),
        Some(Pcid {
            pcid: 1,
            fresh: false
        })
    );
    // Une reprise du même espace ne vide rien.
    c.assign(0x1000);
    assert!(!c.user_view(0x1000).is_some_and(|p| p.fresh));
    // Page retirée sans `INVPCID` : la prochaine sortie vide.
    c.flush_user_view(0x1000);
    assert!(c.user_view(0x1000).is_some_and(|p| p.fresh));
    // Espace absent : rien.
    c.flush_user_view(0x5000);
    assert_eq!(c.user_view(0x5000), None);
}

#[test]
fn an_inactive_space_unmapped_comes_back_fresh_in_both_views() {
    let mut c = PcidCache::new();
    c.assign(0x1000);
    let _ = c.user_view(0x1000);
    c.assign(0x3000);
    // Retrait dans 0x1000 inactif : sa case est évincée.
    c.invalidate(0x1000);
    assert_eq!(c.pcid_of(0x1000), None);
    let back = c.assign(0x1000);
    assert!(back.fresh);
    assert!(c.user_view(0x1000).is_some_and(|p| p.fresh));
}

#[test]
fn a_kernel_mapping_change_evicts_every_space_but_the_active_one() {
    let mut c = PcidCache::new();
    c.assign(0x1000);
    c.assign(0x3000);
    c.assign(0x5000);
    let _ = c.user_view(0x5000);
    c.invalidate_all_but(0x5000);
    assert_eq!(c.pcid_of(0x1000), None);
    assert_eq!(c.pcid_of(0x3000), None);
    assert_eq!(c.pcid_of(0x5000), Some(3));
    assert!(!c.assign(0x5000).fresh);
    assert!(c.assign(0x1000).fresh);
}

#[test]
fn a_pcid_of_a_space_not_in_the_cache_is_none() {
    let mut c = PcidCache::new();
    assert_eq!(c.pcid_of(0x1000), None);
    c.assign(0x1000);
    assert_eq!(c.pcid_of(0x1000), Some(1));
}

// ---- Vue utilisateur des tables du noyau ----

fn regions() -> [ViewRegion; 2] {
    [
        ViewRegion {
            start: 0xFFFF_FFFF_8000_0000,
            end: 0xFFFF_FFFF_8000_2000,
            writable: false,
            executable: true,
        },
        ViewRegion {
            start: 0xFFFF_FFFF_E400_0000,
            end: 0xFFFF_FFFF_E400_6000,
            writable: true,
            executable: false,
        },
    ]
}

fn leaf(va: u64) -> Leaf {
    Leaf {
        va,
        size: 4096,
        user: false,
        writable: false,
        executable: false,
        global: false,
    }
}

#[test]
fn a_supervisor_page_of_a_listed_region_is_allowed() {
    let r = regions();
    assert!(entry_view_allowed(&r, &leaf(0xFFFF_FFFF_8000_1000)));
    let exec = Leaf {
        executable: true,
        global: true,
        ..leaf(0xFFFF_FFFF_8000_0000)
    };
    assert!(entry_view_allowed(&r, &exec));
    let rw = Leaf {
        writable: true,
        ..leaf(0xFFFF_FFFF_E400_5000)
    };
    assert!(entry_view_allowed(&r, &rw));
}

#[test]
fn any_other_kernel_page_is_refused() {
    let r = regions();
    assert!(!entry_view_allowed(&r, &leaf(0xFFFF_FFFF_8000_2000)));
    assert!(!entry_view_allowed(&r, &leaf(0xFFFF_8000_0000_0000)));
    // Page qui déborde de la région (grande page).
    let big = Leaf {
        size: 0x20_0000,
        ..leaf(0xFFFF_FFFF_8000_0000)
    };
    assert!(!entry_view_allowed(&r, &big));
    // Utilisateur, exécutable ou globale hors du texte, inscriptible dans le texte.
    for bad in [
        Leaf {
            user: true,
            ..leaf(0xFFFF_FFFF_8000_0000)
        },
        Leaf {
            executable: true,
            ..leaf(0xFFFF_FFFF_E400_0000)
        },
        Leaf {
            global: true,
            ..leaf(0xFFFF_FFFF_E400_0000)
        },
        Leaf {
            writable: true,
            ..leaf(0xFFFF_FFFF_8000_0000)
        },
    ] {
        assert!(!entry_view_allowed(&r, &bad), "{bad:?}");
    }
}

const GIB: u64 = 1 << 30;

#[test]
fn the_init_image_lies_on_2_mib_in_4_to_64_gib() {
    for r in [0, 1, 12_345, u64::MAX / 3, u64::MAX] {
        let l = init_layout(r, r, 10 * 4096).unwrap();
        assert_eq!(l.base % (2 << 20), 0);
        assert!(l.base >= 4 * GIB && l.base + 10 * 4096 <= 64 * GIB, "{l:?}");
    }
    // La dernière base possible reste sous 64 Gio, image comprise.
    let span = GIB;
    let slots = (60 * GIB - span) / (2 << 20) + 1;
    let last = init_layout(slots - 1, 0, span).unwrap();
    assert_eq!(last.base + span, 64 * GIB);
    assert_eq!(init_layout(slots, 0, span).unwrap().base, 4 * GIB);
}

#[test]
fn the_init_stack_lies_in_64_to_128_gib_above_a_guard_page() {
    for r in [0, 7, u64::MAX / 5, u64::MAX] {
        let l = init_layout(0, r, 4096).unwrap();
        assert_eq!(l.stack_top % 4096, 0);
        let bottom = l.stack_top - INIT_STACK_PAGES * 4096;
        // La page de garde, sous la pile, est encore dans la plage.
        assert!(bottom - 4096 >= 64 * GIB, "{l:?}");
        assert!(l.stack_top <= 128 * GIB, "{l:?}");
    }
    assert_eq!(INIT_STACK_PAGES * 4096, 256 * 1024);
}

#[test]
fn the_init_message_buffer_lies_under_the_stack_guard_page_in_its_range() {
    for r in [0, 7, u64::MAX / 5, u64::MAX] {
        let l = init_layout(0, r, 4096).unwrap();
        let bottom = l.stack_top - INIT_STACK_PAGES * 4096;
        // Tampon, page de garde, pile : un débordement de la pile faute
        // sur la garde avant d'atteindre le tampon.
        assert_eq!(l.messages(), bottom - 2 * 4096, "{l:?}");
        assert!(l.messages() >= 64 * GIB, "{l:?}");
    }
    assert_eq!(init_layout(0, 0, 4096).unwrap().messages(), 64 * GIB);
}

#[test]
fn an_init_image_too_large_for_its_range_is_refused() {
    assert!(init_layout(0, 0, GIB).is_some());
    assert_eq!(init_layout(0, 0, GIB + 1), None);
    assert_eq!(init_layout(0, 0, 0), None);
    assert_eq!(init_layout(0, 0, u64::MAX), None);
}

// ---- Cache de PCID contre un modèle de TLB ----

/// TLB simulée : chaque entrée est la traduction de la page `va` de
/// l'espace `root`, à la génération `generation` de sa projection, rangée
/// sous l'étiquette `tag` (PCID ; `| 0x800` pour la vue utilisateur).
/// Une page du noyau (`KERNEL_VA`) est commune à tous les espaces.
struct Tlb {
    entries: std::vec::Vec<(u16, u64, u64, u64)>,
}

const USER_TAG: u16 = 0x800;
const KERNEL_VA: u64 = 99;
const ROOTS: u64 = 12;
const PAGES: u64 = 4;

/// Générateur xorshift : suites reproductibles, sans dépendance.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// Le cœur simulé : le cache sous test, la TLB, l'état des projections, et
/// la règle d'une sortie (vidage demandé par le cache, ou `INVPCID`).
struct Core {
    cache: PcidCache,
    tlb: Tlb,
    /// Génération de chaque page de chaque espace ; `KERNEL_VA` à part.
    generation: std::collections::BTreeMap<(u64, u64), u64>,
    kernel_generation: u64,
    active: u64,
    tag: u16,
    invpcid: bool,
    /// Accès servis par la TLB (preuve que le modèle exerce les reprises).
    hits: u64,
}

impl Core {
    fn current(&self, root: u64, va: u64) -> u64 {
        if va == KERNEL_VA {
            self.kernel_generation
        } else {
            self.generation.get(&(root, va)).copied().unwrap_or(0)
        }
    }

    fn flush_tag(&mut self, tag: u16) {
        self.tlb.entries.retain(|e| e.0 != tag);
    }

    fn invlpg(&mut self, tag: u16, va: u64) {
        self.tlb.entries.retain(|e| !(e.0 == tag && e.2 == va));
    }

    /// `mov cr3` vers l'espace `root` (vue du noyau).
    fn load(&mut self, root: u64) {
        let p = self.cache.assign(root);
        if p.fresh {
            self.flush_tag(p.pcid);
        }
        self.active = root;
        self.tag = p.pcid;
    }

    /// Accès à `va` sous l'étiquette `tag` : une entrée présente doit être
    /// celle de l'espace actif, à la génération courante.
    fn access(&mut self, tag: u16, va: u64) {
        let want = self.current(self.active, va);
        let hit = self
            .tlb
            .entries
            .iter()
            .find(|e| e.0 == tag && e.2 == va)
            .copied();
        match hit {
            Some((_, root, _, generation)) => {
                assert!(
                    va == KERNEL_VA || root == self.active,
                    "page {va} de l'espace {root} lue depuis {}",
                    self.active
                );
                assert_eq!(generation, want, "traduction périmée de la page {va}");
                self.hits += 1;
            }
            None => self.tlb.entries.push((tag, self.active, va, want)),
        }
    }

    /// Sortie vers la vue utilisateur, accès, retour au noyau.
    fn user_access(&mut self, va: u64) {
        let p = self
            .cache
            .user_view(self.active)
            .expect("espace actif en cache");
        assert_eq!(p.pcid, self.tag);
        let tag = p.pcid | USER_TAG;
        if p.fresh {
            self.flush_tag(tag);
        }
        self.access(tag, va);
    }

    /// Page `va` retirée de l'espace `root`.
    fn unmap(&mut self, root: u64, va: u64) {
        *self.generation.entry((root, va)).or_default() += 1;
        if root == self.active {
            self.invlpg(self.tag, va);
            if self.invpcid {
                self.invlpg(self.tag | USER_TAG, va);
            } else {
                self.cache.flush_user_view(root);
            }
        } else {
            self.cache.invalidate(root);
        }
    }

    /// Espace `root` mort, sa racine reprise par un nouvel espace.
    fn retire(&mut self, root: u64) {
        for va in 0..PAGES {
            *self.generation.entry((root, va)).or_default() += 1;
        }
        self.cache.invalidate(root);
    }

    /// Page du noyau changée (non globale : tables isolées).
    fn kernel_change(&mut self) {
        self.kernel_generation += 1;
        self.invlpg(self.tag, KERNEL_VA);
        self.cache.invalidate_all_but(self.active);
    }
}

fn run_model(seed: u64, steps: u64) -> u64 {
    let mut rng = Rng(seed);
    let mut core = Core {
        cache: PcidCache::new(),
        tlb: Tlb {
            entries: std::vec::Vec::new(),
        },
        generation: std::collections::BTreeMap::new(),
        kernel_generation: 0,
        active: 0,
        tag: 0,
        invpcid: seed.is_multiple_of(2),
        hits: 0,
    };
    core.load(1);
    for _ in 0..steps {
        let va = rng.below(PAGES);
        match rng.below(10) {
            0 | 1 => {
                let root = 1 + rng.below(ROOTS);
                if root != core.active {
                    core.load(root);
                }
            }
            2 | 3 => core.access(core.tag, va),
            4 | 5 => core.user_access(va),
            6 => core.unmap(core.active, va),
            7 => core.unmap(1 + rng.below(ROOTS), va),
            8 => {
                let root = 1 + rng.below(ROOTS);
                if root != core.active {
                    core.retire(root);
                }
            }
            _ => {
                if rng.below(4) == 0 {
                    core.kernel_change();
                } else {
                    core.access(core.tag, KERNEL_VA);
                }
            }
        }
    }
    core.hits
}

#[test]
fn the_pcid_cache_never_lets_a_stale_or_foreign_translation_be_read() {
    // Douze espaces pour huit cases : reprises, évictions, retraits dans
    // un espace actif et inactif, pages du noyau changées ; avec et sans
    // `INVPCID`. Le modèle doit aussi servir des accès depuis la TLB
    // (sinon il ne prouverait rien des cases reprises).
    let steps = if cfg!(miri) { 2_000 } else { 50_000 };
    for seed in 1..=8_u64 {
        let hits = run_model(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15), steps);
        assert!(
            hits > steps / 10,
            "seed {seed} : {hits} accès servis par la TLB"
        );
    }
}

/// Tampon de messages, garde et pile tiennent dans une seule page de
/// 2 Mio (0.30.1) : une seule table de pages les couvre, prise dès le
/// premier appel du fil. Avant, un sommet tiré à moins de 66 pages
/// au-dessus d'une frontière de 2 Mio coupait la plage en deux, et la
/// pile qui la passait plus tard débitait au processus une table de plus,
/// gardée jusqu'à sa mort (scénario `spawn`, « quota not back »).
#[test]
fn the_message_buffer_guard_and_stack_never_cross_a_2_mib_boundary() {
    let big = 2u64 << 20;
    let draws = (0..5_000u64).chain([u64::MAX / 7, u64::MAX / 3, u64::MAX - 1, u64::MAX]);
    let mut tops = std::collections::BTreeSet::new();
    for r in draws {
        let l = init_layout(0, r, 4096).unwrap();
        let low = l.messages();
        assert_eq!(low / big, (l.stack_top - 1) / big, "{r} : {l:?}");
        assert_eq!(l.stack_top - low, (INIT_STACK_PAGES + 2) * 4096);
        assert!(low >= 64 * GIB && l.stack_top <= 128 * GIB, "{l:?}");
        tops.insert(l.stack_top);
    }
    // Le hasard garde ses places : chaque tirage voisin en donne une autre.
    assert_eq!(tops.len(), 5_004);
    // Places possibles : 447 par page de 2 Mio, 32 768 pages de 2 Mio.
    let last = init_layout(0, 447 * 32_768 - 1, 4096).unwrap();
    assert_eq!(last.stack_top, 128 * GIB);
    assert_eq!(
        init_layout(0, 447 * 32_768, 4096).unwrap().messages(),
        64 * GIB
    );
}

/// 0.32.0 : le nom qu'un lanceur donne à son enfant, tiré de son premier
/// argument (dernier élément du chemin, sans extension), réduit à
/// l'alphabet de `process_name` et à 15 octets ; rien si rien ne reste.
#[test]
fn a_child_is_named_after_its_first_argument() {
    let check = |arg: &str, want: &str| {
        let (bytes, len) = process_name_of(arg);
        assert_eq!(&bytes[..len], want.as_bytes(), "{arg}");
    };
    check("/bin/terminal", "terminal");
    check("Moniteur.elf", "moniteur");
    check("/apps/editeur_de_texte-tres-long", "editeur-de-text");
    check("a b", "a-b");
    check("-x", "x");
    check("/", "");
    check("été", "t");
    check("", "");
}

/// E-1 de l'audit (0.36.0) : un `rdrand` en panne (succès annoncé, valeur
/// constante) ne décide pas du placement, et ne passe pas pour une source.
#[test]
fn a_constant_generator_is_not_a_source_and_does_not_fix_the_layout() {
    let broken = |tsc: u64| Entropy {
        rdrand: Some((u64::MAX, u64::MAX)),
        rdseed: None,
        tsc: [tsc, tsc + 90],
    };
    let mixed = broken(1000).mix();
    assert!(!mixed.rdrand && !mixed.rdseed);
    assert_ne!(mixed.words, broken(1001).mix().words);
    assert_ne!(mixed.words.0, mixed.words.1);
}

/// Chaque mot de chaque source change les deux mots rendus.
#[test]
fn every_word_of_entropy_reaches_both_results() {
    let words = |w: [u64; 6]| {
        Entropy {
            rdrand: Some((w[0], w[1])),
            rdseed: Some((w[2], w[3])),
            tsc: [w[4], w[5]],
        }
        .mix()
    };
    let base = [11, 22, 33, 44, 55, 66];
    let first = words(base);
    assert!(first.rdrand && first.rdseed);
    for i in 0..6 {
        for bit in [0, 31, 63] {
            let mut other = base;
            other[i] ^= 1 << bit;
            let (a, b) = words(other).words;
            assert!(
                a != first.words.0 && b != first.words.1,
                "mot {i}, bit {bit}"
            );
        }
    }
}
