//! Commande `check` : formatage, lints, tests, puis Miri.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::changed::Plan;
use crate::timing;

/// Nightly figé, utilisé uniquement pour Miri (voir `docs/dependencies.md`).
pub const MIRI_TOOLCHAIN: &str = "nightly-2026-12-06";

/// Nom du paquet Cargo d'une crate `lib/<dir>` : `basalte-<dir>`.
fn package_name(dir: &str) -> String {
    format!("basalte-{dir}")
}

/// Une étape de vérification : un programme et ses arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub name: &'static str,
    pub program: &'static str,
    pub args: Vec<String>,
    /// Étape sautée tant qu'il n'existe aucune crate `lib/*`.
    pub needs_libs: bool,
    /// Étape sautée quand `docs/manual/` n'existe pas.
    pub needs_manual: bool,
}

/// Ce qui existe dans le dépôt, dont dépendent certaines étapes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Present {
    /// Au moins une crate `lib/*`.
    pub libs: bool,
    /// Le dossier `docs/manual/`.
    pub manual: bool,
}

/// Raison de sauter `step`, ou `None` pour l'exécuter.
pub fn skip_reason(step: &Step, present: Present) -> Option<&'static str> {
    if step.needs_libs && !present.libs {
        Some("aucune crate dans lib/")
    } else if step.needs_manual && !present.manual {
        Some("pas de docs/manual/")
    } else {
        None
    }
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| (*a).to_string()).collect()
}

/// Crates binaires présentes dans l'espace de travail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binaries {
    /// La crate `kernel/` existe (le chargeur vient de Galet, `galet.rev`).
    pub kernel: bool,
}

/// `cargo <command> --locked --target-dir <target_dir>` suivi de `rest` :
/// chaque appel de cargo qui compile refuse de modifier `Cargo.lock` et
/// écrit dans le dossier cible de `xtask` (voir `build::target_dir`), quel
/// que soit `CARGO_TARGET_DIR`.
fn cargo_args(command: &[&str], target_dir: &Path, rest: &[&str]) -> Vec<String> {
    let mut args = strings(command);
    args.extend(strings(&["--locked", "--target-dir"]));
    args.push(target_dir.display().to_string());
    args.extend(strings(rest));
    args
}

/// `cargo clippy --locked --target-dir <dir> -p <package> [--features
/// <features>] --target <target> -- -D warnings`.
fn clippy_target(
    name: &'static str,
    packages: &[&str],
    features: &[&str],
    target: &str,
    target_dir: &Path,
) -> Step {
    let mut tail: Vec<&str> = packages.iter().flat_map(|p| ["-p", p]).collect();
    tail.extend(features.iter().flat_map(|f| ["--features", f]));
    tail.extend(["--target", target, "--", "-D", "warnings"]);
    Step {
        name,
        program: "cargo",
        args: cargo_args(&["clippy"], target_dir, &tail),
        needs_libs: false,
        needs_manual: false,
    }
}

/// Étape lancée sans condition sur ce qui existe dans le dépôt.
fn plain_step(name: &'static str, args: Vec<String>) -> Step {
    Step {
        name,
        program: "cargo",
        args,
        needs_libs: false,
        needs_manual: false,
    }
}

/// `-p <package>` pour chaque paquet.
fn package_args(packages: &[String]) -> Vec<String> {
    packages
        .iter()
        .flat_map(|p| ["-p".to_string(), p.clone()])
        .collect()
}

fn fmt_step() -> Step {
    plain_step("fmt", strings(&["fmt", "--all", "--check"]))
}

/// Clippy sur l'hôte : tout l'espace de travail si `packages` est vide,
/// sinon ces seuls paquets.
fn clippy_host_step(packages: &[String], target_dir: &Path) -> Step {
    let mut rest = if packages.is_empty() {
        strings(&["--workspace"])
    } else {
        package_args(packages)
    };
    rest.extend(strings(&["--all-targets", "--", "-D", "warnings"]));
    let rest: Vec<&str> = rest.iter().map(String::as_str).collect();
    plain_step("clippy-host", cargo_args(&["clippy"], target_dir, &rest))
}

/// Tests sur l'hôte : les membres par défaut si `packages` est vide, sinon
/// ces seuls paquets.
fn test_host_step(packages: &[String], target_dir: &Path) -> Step {
    let mut args = cargo_args(&["test"], target_dir, &[]);
    args.extend(package_args(packages));
    plain_step("test-host", args)
}

/// Contrôle « aucun C » (`noc`) : `cargo tree` pour l'hôte et la cible du
/// noyau, aucune crate `*-sys` ni outil de construction C.
fn no_c_step(target_dir: &Path) -> Step {
    plain_step(
        "no-c",
        cargo_args(&["run"], target_dir, &["-p", "xtask", "--", "no-c"]),
    )
}

fn docs_step(target_dir: &Path) -> Step {
    Step {
        needs_manual: true,
        ..plain_step(
            "docs",
            cargo_args(&["run"], target_dir, &["-p", "xtask", "--", "docs"]),
        )
    }
}

/// `cargo xtask std-dep` : les crates de l'exécution construites comme
/// dépendances de `std` (exigence A8 de Pyrite, 0.11.0).
fn std_dep_step(target_dir: &Path) -> Step {
    Step {
        needs_libs: true,
        ..plain_step(
            "std-dep",
            cargo_args(&["run"], target_dir, &["-p", "xtask", "--", "std-dep"]),
        )
    }
}

/// Test assez long sous Miri pour avoir sa propre étape : `dir` est le
/// dossier de sa bibliothèque dans `lib/`, `test` son chemin complet pour
/// libtest (`<module>::tests::<nom>`, dans `src/<module>.rs`), `label` le
/// suffixe de son étape.
pub struct MiriAlone {
    pub dir: &'static str,
    pub test: &'static str,
    pub label: &'static str,
}

/// Tests exécutés seuls sous Miri. Mesuré : sous Miri, ce test de
/// `basalte-paging` prend à lui seul 19,2 s et les 97 autres 17,5 s ;
/// ensemble, 36,6 s, l'étape Miri la plus longue de `check`. Les quatre de
/// `basalte-cap` (0.4.46) : mesurés seuls et en série, 108, 89, 73 et 56 s
/// sur environ 830 s pour le paquet ; l'étape `miri-cap` était la plus
/// longue de `check` (555 à 575 s). Le test aléatoire de l'attente par
/// adresse (0.4.50) : 33 s seul ; avec lui, `miri-cap` passait de 287 à
/// 350 s.
pub const MIRI_ALONE: &[MiriAlone] = &[
    MiriAlone {
        dir: "paging",
        test: "physmap::tests::the_walk_decides_like_a_walk_over_every_block",
        label: "walk",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::protect_and_unmap_touch_at_most_512_entries_per_call_and_say_how_far",
        label: "protect",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::a_deep_chain_of_processes_dies_without_recursion",
        label: "chain",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::random_handle_operations_keep_every_list_consistent",
        label: "random",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::a_long_sparse_range_walks_at_most_512_tables_per_call",
        label: "sparse",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::interleaved_bucket_walks_keep_one_sorted_key_per_address_and_arrival_order",
        label: "futex",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::object_destroy_empties_at_most_a_step_of_handles_and_the_work_list_the_rest",
        label: "destroy",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::destroying_a_process_with_many_handles_kills_it_at_once_and_revokes_by_steps",
        label: "revoke",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::random_interleavings_keep_notifications_waits_and_the_wheel_consistent",
        label: "interleave",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::random_interleavings_with_a_crowd_keep_held_bits_moving_to_live_waiters",
        label: "crowd",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::messages::random_exchanges_keep_queues_reply_slots_and_the_wheel_consistent",
        label: "exchange",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::messages::the_fast_path_leaves_every_state_as_the_slow_path_does",
        label: "fastpath",
    },
    // Propriété aléatoire de la révocation par étiquette (relecture finale
    // du jalon 1.6) : environ 3 min sous Miri.
    MiriAlone {
        dir: "cap",
        test: "tests::revoke::random_revokes_leave_no_targeted_handle_call_or_reply_alive",
        label: "revoke-random",
    },
    // Remplit la table des projections (4 096) : 585 s des 2 263 s de
    // `miri-cap` mesurées seules et en série (0.5.17).
    MiriAlone {
        dir: "cap",
        test: "tests::unmap_cuts_at_its_stop_not_at_the_end_of_the_range",
        label: "unmap",
    },
    // Les cinq plus longs de `miri-cap` en 0.36.0 : 740, 707, 565, 522 et
    // 425 s des 8 572 s mesurées essai par essai ; la CI coupe une étape à
    // 90 min.
    MiriAlone {
        dir: "cap",
        test: "tests::audit::random_trees_and_deaths_lose_no_one_and_keep_the_bound",
        label: "trees",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::unmapping_a_whole_lazy_mapping_gives_every_table_back",
        label: "lazy-unmap",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::a_lazy_mapping_writes_no_entry_until_a_fault_takes_its_page",
        label: "lazy-fault",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::audit::recreating_faster_than_teardown_stops_at_the_parents_limit",
        label: "recreate",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::review17::c1_every_holder_combination_keeps_the_endpoint_until_the_caller_leaves",
        label: "holders",
    },
    // Seconde moitié de `miri-cap` (0.38.0), qui prenait 84 min sur la CI
    // de la 0.37.0 pour une coupure à 90 : ses 21 essais les plus longs,
    // d'après ce journal (durée de chacun en secondes). Les 310 autres y
    // prenaient ensemble 2505 s. À refaire quand une des deux moitiés
    // dépasse une heure.
    // 224 s.
    MiriAlone {
        dir: "cap",
        test: "tests::audit::an_ancestor_dying_while_its_dying_descendants_wait_loses_none",
        label: "long",
    },
    // 213 s.
    MiriAlone {
        dir: "cap",
        test: "tests::audit::a_backlog_of_killed_children_does_not_delay_the_death_of_another",
        label: "long",
    },
    // 199 s.
    MiriAlone {
        dir: "cap",
        test: "tests::audit::a_whole_tree_killed_at_once_does_not_delay_the_death_of_another",
        label: "long",
    },
    // 162 s.
    MiriAlone {
        dir: "cap",
        test: "tests::lend::a_dead_process_holding_nothing_lent_returns_its_whole_limit_before_its_notification",
        label: "long",
    },
    // 159 s.
    MiriAlone {
        dir: "cap",
        test: "tests::audit::living_children_that_each_kill_their_own_do_not_delay_another",
        label: "long",
    },
    // 156 s.
    MiriAlone {
        dir: "cap",
        test: "tests::the_teardown_serves_in_arrival_order_and_alternates_memories_and_processes",
        label: "long",
    },
    // 155 s.
    MiriAlone {
        dir: "cap",
        test: "tests::lend::a_lender_whose_memory_is_held_is_dead_and_notified_at_once",
        label: "long",
    },
    // 154 s.
    MiriAlone {
        dir: "cap",
        test: "tests::audit::the_tree_depth_is_bounded_and_a_deepest_chain_is_torn_down",
        label: "long",
    },
    // 136 s.
    MiriAlone {
        dir: "cap",
        test: "tests::fastpath::the_fast_path_waits_for_the_refills_left_by_the_refill_bound",
        label: "long",
    },
    // 114 s.
    MiriAlone {
        dir: "cap",
        test: "tests::smp::a_teardown_waits_for_a_thread_running_on_another_core",
        label: "long",
    },
    // 111 s.
    MiriAlone {
        dir: "cap",
        test: "tests::lend::a_dying_child_ends_before_its_killed_creator_is_notified",
        label: "long",
    },
    // 106 s.
    MiriAlone {
        dir: "cap",
        test: "tests::the_death_of_a_supervisor_releases_descendants_before_its_notification",
        label: "long",
    },
    // 99 s.
    MiriAlone {
        dir: "cap",
        test: "tests::a_lazy_mapping_short_of_one_table_takes_none",
        label: "long",
    },
    // 99 s.
    MiriAlone {
        dir: "cap",
        test: "tests::no_member_of_a_budget_group_outlives_its_holder",
        label: "long",
    },
    // 69 s.
    MiriAlone {
        dir: "cap",
        test: "tests::a_partly_sealed_memory_unseals_exactly_its_sealed_frames_at_death",
        label: "long",
    },
    // 65 s.
    MiriAlone {
        dir: "cap",
        test: "tests::refills_rotate_between_groups_due_at_the_same_tick",
        label: "long",
    },
    // 64 s.
    MiriAlone {
        dir: "cap",
        test: "tests::messages::a_queued_receiver_outlives_its_handle_and_destruction_during_the_dismissal_is_safe",
        label: "long",
    },
    // 63 s.
    MiriAlone {
        dir: "cap",
        test: "tests::stats::a_process_that_dies_under_the_cursor_neither_stops_nor_leaks_the_reading",
        label: "long",
    },
    // 52 s.
    MiriAlone {
        dir: "cap",
        test: "tests::audit::the_cost_of_a_teardown_is_that_of_its_units",
        label: "long",
    },
    // 48 s.
    MiriAlone {
        dir: "cap",
        test: "tests::fastpath::the_fast_path_waits_for_the_deadlines_left_by_the_wake_bound",
        label: "long",
    },
    // 47 s.
    MiriAlone {
        dir: "cap",
        test: "tests::a_dead_process_signals_its_end_notification_once_its_quota_is_back",
        label: "long",
    },
    // Révocation des mémoires (0.38.0) : 20 à 240 s chacun ; ensemble dans
    // une étape, `miri-cap` étant à 84 min sur la CI, coupée à 90.
    MiriAlone {
        dir: "cap",
        test: "tests::revocable::a_kept_projection_faults_after_the_revocation_and_never_reaches_the_next_memory",
        label: "revocable",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::revocable::every_descendant_falls_even_through_a_closed_link",
        label: "revocable",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::revocable::a_long_revocation_goes_by_bounded_steps_and_nothing_new_is_born_meanwhile",
        label: "revocable",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::revocable::the_client_may_unmap_or_die_between_two_steps",
        label: "revocable",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::revocable::split_and_merged_projections_all_fall",
        label: "revocable",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::revocable::a_revocable_memory_is_mapped_only_by_who_accepts_it",
        label: "revocable",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::revocable::only_the_author_of_a_derivation_revokes_it",
        label: "revocable",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::revocable::a_second_revocation_finds_a_dead_handle",
        label: "revocable",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::revocable::the_death_of_the_author_revokes_before_it_is_announced",
        label: "revocable",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::revocable::a_derivation_or_projection_refused_for_quota_leaves_nothing",
        label: "revocable",
    },
    MiriAlone {
        dir: "cap",
        test: "tests::revocable::random_revocations_leave_no_projection_behind",
        label: "revocable",
    },
];

/// Étapes Miri : une par paquet, `miri-<dossier>` (`basalte-` ôté), chacune
/// dans son propre groupe (`lanes`) ; sans paquet, une seule étape `miri`,
/// sautée faute de crate dans `lib/`. Miri exécute les tests d'un paquet
/// sur un seul cœur : un paquet par processus, les paquets en même temps,
/// et la durée de Miri est celle du paquet le plus long. Un test de
/// [`MIRI_ALONE`] a en plus sa propre étape, `miri-<dossier>-<label>`
/// (`-- --exact <test>`), et l'étape du paquet l'écarte
/// (`-- --exact --skip <test>`) : chaque test tourne une fois. Des tests
/// voisins de même étiquette partagent une étape (0.38.0).
fn miri_steps(packages: &[String], target_dir: &Path) -> Vec<Step> {
    if packages.is_empty() {
        return vec![miri_step("miri", &[], &[], target_dir)];
    }
    // Quelques noms d'étapes, pour la durée de la commande.
    let leak = |name: String| -> &'static str { name.leak() };
    let mut steps = Vec::new();
    for package in packages {
        let dir = package.strip_prefix("basalte-").unwrap_or(package);
        let package = std::slice::from_ref(package);
        let alone: Vec<&MiriAlone> = MIRI_ALONE.iter().filter(|a| a.dir == dir).collect();
        let mut filter = Vec::new();
        if !alone.is_empty() {
            filter.push("--exact");
            for a in &alone {
                filter.extend(["--skip", a.test]);
            }
        }
        steps.push(miri_step(
            leak(format!("miri-{dir}")),
            package,
            &filter,
            target_dir,
        ));
        for group in alone.chunk_by(|a, b| a.label == b.label) {
            let mut filter = vec!["--exact"];
            filter.extend(group.iter().map(|a| a.test));
            steps.push(miri_step(
                leak(format!("miri-{dir}-{}", group[0].label)),
                package,
                &filter,
                target_dir,
            ));
        }
    }
    steps
}

/// Étape Miri `name` sur `packages`, avec `filter` passé à libtest
/// (après `--`) s'il n'est pas vide.
fn miri_step(name: &'static str, packages: &[String], filter: &[&str], target_dir: &Path) -> Step {
    let mut args = cargo_args(
        &[&format!("+{MIRI_TOOLCHAIN}"), "miri", "test"],
        target_dir,
        &[],
    );
    args.extend(package_args(packages));
    if !filter.is_empty() {
        args.push("--".to_string());
        args.extend(strings(filter));
    }
    Step {
        needs_libs: true,
        ..plain_step(name, args)
    }
}

fn clippy_kernel_step(target_dir: &Path) -> Step {
    clippy_target(
        "clippy-kernel",
        &[
            crate::changed::KERNEL,
            crate::changed::USER_SYS,
            crate::changed::USER_INIT,
            crate::changed::USER_PROBES,
            crate::changed::USER_PINGPONG,
            crate::changed::USER_STATUS,
            crate::changed::USER_DRIVERS,
        ],
        // Le module des mesures et sa décomposition n'existent qu'avec
        // `bench-trace` (qui implique `bench`), inertes sinon.
        &["basalte-kernel/bench-trace"],
        "x86_64-unknown-none",
        target_dir,
    )
}

fn qemu_step(target_dir: &Path) -> Step {
    plain_step(
        "qemu-test",
        cargo_args(&["run"], target_dir, &["-p", "xtask", "--", "test"]),
    )
}

/// Étapes dans l'ordre d'exécution, en fonction des dossiers `lib/<dir>`
/// existants. Les étapes Miri et `docs` sont toujours présentes ; `run`
/// saute la première s'il n'y a aucune crate de bibliothèque, la seconde
/// s'il n'y a pas de manuel (`skip_reason`).
///
/// Les étapes `clippy-kernel` et `qemu-test` ne sont présentes que si la
/// crate `kernel/` existe ; le chargeur, Galet, a son propre banc (ses
/// lints, Miri et scénarios), et `qemu-test` le construit à la révision de
/// `galet.rev`. Toutes sauf `fmt` passent `--locked` et `--target-dir
/// <target_dir>` à cargo.
pub fn steps(lib_dirs: &[String], binaries: Binaries, target_dir: &Path) -> Vec<Step> {
    let libs: Vec<String> = lib_dirs.iter().map(|d| package_name(d)).collect();
    let mut steps = vec![
        fmt_step(),
        no_c_step(target_dir),
        clippy_host_step(&[], target_dir),
        test_host_step(&[], target_dir),
        docs_step(target_dir),
        std_dep_step(target_dir),
    ];
    steps.extend(miri_steps(&libs, target_dir));
    if binaries.kernel {
        steps.push(clippy_kernel_step(target_dir));
        steps.push(qemu_step(target_dir));
    }
    steps
}

/// Étapes de `check --changed` pour `plan`, dans l'ordre de [`steps`] :
/// toutes celles de `check` si le plan touche tout ; sinon `fmt`, puis
/// clippy et les tests de l'hôte et Miri limités aux paquets du plan, la
/// vérification du manuel, les clippy des cibles et les scénarios QEMU que
/// le plan demande (et dont les crates existent).
pub fn changed_steps(
    plan: &Plan,
    lib_dirs: &[String],
    binaries: Binaries,
    target_dir: &Path,
) -> Vec<Step> {
    if plan.everything.is_some() {
        return steps(lib_dirs, binaries, target_dir);
    }
    // Rapide (deux `cargo tree`) : toujours, comme `fmt`.
    let mut steps = vec![fmt_step(), no_c_step(target_dir)];
    if !plan.host.is_empty() {
        steps.push(clippy_host_step(&plan.host, target_dir));
        steps.push(test_host_step(&plan.host, target_dir));
    }
    if plan.docs {
        steps.push(docs_step(target_dir));
    }
    if !plan.miri.is_empty() {
        steps.extend(miri_steps(&plan.miri, target_dir));
    }
    if plan.clippy_kernel && binaries.kernel {
        steps.push(clippy_kernel_step(target_dir));
    }
    if plan.qemu && binaries.kernel {
        steps.push(qemu_step(target_dir));
    }
    steps
}

/// Ce que demande `cargo xtask check` d'après ses arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// `check` : toutes les étapes, la porte avant chaque commit.
    Full,
    /// `check --changed [<git-ref>]` : les étapes que touchent les fichiers
    /// modifiés depuis cette référence (`HEAD` par défaut).
    Changed(String),
}

/// Mode de `check <args>` ; une référence ne peut pas commencer par `-`
/// (elle serait prise pour une option de git).
pub fn mode(args: &[String]) -> Result<Mode, String> {
    match args {
        [] => Ok(Mode::Full),
        [flag] if flag == "--changed" => Ok(Mode::Changed("HEAD".to_string())),
        [flag, reference] if flag == "--changed" && !reference.starts_with('-') => {
            Ok(Mode::Changed(reference.clone()))
        }
        _ => Err(format!(
            "arguments de check refusés : {args:?} (usage : cargo xtask check \
             [--changed [<git-ref>]])"
        )),
    }
}

/// Noms (triés) des sous-dossiers de `dir` contenant un `Cargo.toml`.
pub fn lib_crates(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().join("Cargo.toml").is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

/// Racine de l'espace de travail (parent du dossier de `xtask`).
pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask est dans l'espace de travail")
        .to_path_buf()
}

/// Commande `program` lancée depuis la racine de l'espace de travail,
/// quel que soit le dossier d'où `xtask` a été appelé : dans un
/// sous-dossier, une commande cargo ne viserait que le paquet de ce
/// dossier. Toutes les commandes que lance `xtask` en partent.
pub fn root_command(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(workspace_root());
    cmd
}

/// Commande d'une étape, lancée depuis la racine, entrée standard fermée
/// (Miri attend sinon sur un terminal interactif).
fn step_command(step: &Step) -> Command {
    let mut cmd = root_command(step.program);
    cmd.args(&step.args).stdin(Stdio::null());
    cmd
}

/// Dernière ligne de `check --changed`.
pub const CHANGED_REMINDER: &str =
    "rappel : --changed est une boucle rapide ; avant chaque commit, `cargo xtask check` complet";

/// `check <args>` : toutes les étapes, ou celles du plan de `--changed`
/// (affiché d'abord, puis suivi de [`CHANGED_REMINDER`]).
pub fn run(args: &[String]) -> ExitCode {
    let mode = match mode(args) {
        Ok(mode) => mode,
        Err(err) => {
            eprintln!("erreur : {err}");
            return ExitCode::FAILURE;
        }
    };
    let root = workspace_root();
    let lib_dirs = lib_crates(&root.join("lib"));
    let binaries = Binaries {
        kernel: root.join("kernel/Cargo.toml").is_file(),
    };
    let present = Present {
        libs: !lib_dirs.is_empty(),
        manual: root.join(crate::docs::MANUAL_DIR).is_dir(),
    };
    let target_dir = crate::build::target_dir();
    match mode {
        Mode::Full => run_steps(&steps(&lib_dirs, binaries, &target_dir), present),
        Mode::Changed(reference) => {
            let plan = crate::changed::changed_files(&root, &reference).and_then(|changed| {
                let members = crate::changed::members(&root, &lib_dirs)?;
                let plan = crate::changed::plan(&changed, &members);
                for line in crate::changed::describe(&plan, changed.len()) {
                    println!("{line}");
                }
                Ok(plan)
            });
            let code = match plan {
                Ok(plan) => run_steps(
                    &changed_steps(&plan, &lib_dirs, binaries, &target_dir),
                    present,
                ),
                Err(err) => {
                    eprintln!("erreur : {err}");
                    ExitCode::FAILURE
                }
            };
            println!("{CHANGED_REMINDER}");
            code
        }
    }
}

/// Vrai si `steps` lance QEMU (étape `qemu-test`) : les variables
/// `BASALTE_*` sont alors validées avant la première étape, pas après des
/// minutes de compilation.
pub fn launches_qemu(steps: &[Step]) -> bool {
    steps.iter().any(|step| step.name == "qemu-test")
}

/// Groupes d'étapes, par indices dans `steps` : les étapes d'un groupe
/// s'enchaînent, les groupes tournent en même temps.
///
/// Miri a son propre dossier de construction (`target/miri`) : il ne se
/// dispute pas le verrou de `target` avec les autres étapes, et tourne à
/// côté d'elles, dans son propre groupe. Toutes les autres étapes
/// compilent dans `target` et s'attendraient de toute façon : elles
/// restent ensemble, dans leur ordre.
pub fn lanes(steps: &[Step]) -> Vec<Vec<usize>> {
    let is_miri = |i: &usize| steps[*i].name.starts_with("miri");
    let others: Vec<usize> = (0..steps.len()).filter(|i| !is_miri(i)).collect();
    let mut lanes: Vec<Vec<usize>> = Vec::new();
    if !others.is_empty() {
        lanes.push(others);
    }
    lanes.extend((0..steps.len()).filter(is_miri).map(|i| vec![i]));
    lanes
}

/// Nombre d'étapes du premier groupe `first` (indices dans `steps`) à
/// exécuter avant de lancer les groupes Miri : jusqu'à `qemu-test` compris,
/// aucune sans elle. Les bancs mesurent des temps sous KVM (démarrage,
/// changements de fil) : une trentaine de Miri en même temps les faisait
/// sortir de leurs bornes.
pub fn steps_before_miri(steps: &[Step], first: &[usize]) -> usize {
    first
        .iter()
        .position(|&i| steps[i].name == "qemu-test")
        .map_or(0, |at| at + 1)
}

/// Ce qu'il est advenu d'une étape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Sautée : ce dont elle a besoin n'existe pas (`skip_reason`).
    Skipped(&'static str),
    /// Pas lancée : l'étape nommée, avant elle dans son groupe ou dans le
    /// groupe affiché au fil de l'eau, a échoué.
    NotRun(&'static str),
    /// Interrompue (tous ses processus tués) : l'étape nommée, dans le
    /// groupe affiché au fil de l'eau, a échoué.
    Interrupted(&'static str),
    /// Exécutée : sortie complète (standard et erreur, dans l'ordre),
    /// durée, et raison de l'échec s'il y en a un.
    Ran {
        output: String,
        elapsed: Duration,
        failure: Option<String>,
    },
}

/// Exécute un groupe d'étapes l'une après l'autre ; après un échec, les
/// suivantes ne sont pas lancées. `live` : chaque étape s'affiche au fil
/// de l'eau (en-tête, sortie, durée), sinon sa sortie est recueillie dans
/// son [`Outcome`] et rien n'est affiché (`print_outcome` s'en charge).
fn run_lane(
    steps: &[&Step],
    present: Present,
    live: bool,
    stop: &OnceLock<&'static str>,
) -> Vec<Outcome> {
    let mut outcomes = Vec::new();
    let mut failed: Option<&'static str> = None;
    for step in steps {
        let elsewhere = if live { None } else { stop.get().copied() };
        let outcome = if let Some(name) = failed.or(elsewhere) {
            Outcome::NotRun(name)
        } else if let Some(reason) = skip_reason(step, present) {
            Outcome::Skipped(reason)
        } else {
            if live {
                print_header(step);
            }
            let start = Instant::now();
            let limit = step_limit(step.name);
            let result = if live {
                run_live(step_command(step), limit)
            } else {
                run_captured(step_command(step), stop, limit)
            };
            let (output, failure) = match result {
                Ok(Captured::TimedOut(output)) => (
                    output,
                    Some(format!(
                        "étape {} : délai de {} s dépassé, processus tués",
                        step.name,
                        limit.as_secs()
                    )),
                ),
                Ok(Captured::Interrupted(name)) => {
                    outcomes.push(Outcome::Interrupted(name));
                    failed = Some(name);
                    continue;
                }
                Ok(Captured::Finished(output, status)) if status.success() => {
                    // Code nul : encore faut-il que tous les résultats
                    // attendus soient là (0.6.8 : disque plein, sortie
                    // tronquée, filtre sans effet).
                    let failure = crate::results::verify(step, &output)
                        .err()
                        .map(|why| format!("étape {} : résultats incomplets ({why})", step.name));
                    (output, failure)
                }
                Ok(Captured::Finished(output, status)) => (
                    output,
                    Some(format!("étape {} en échec ({status})", step.name)),
                ),
                Err(err) => (String::new(), Some(format!("étape {} : {err}", step.name))),
            };
            if failure.is_some() {
                failed = Some(step.name);
                if live {
                    let _ = stop.set(step.name);
                }
            }
            Outcome::Ran {
                output,
                elapsed: start.elapsed(),
                failure,
            }
        };
        if live {
            print_outcome(step, &outcome, false);
        }
        outcomes.push(outcome);
    }
    outcomes
}

/// En-tête d'une étape : `==> <étape> : <commande>`.
fn print_header(step: &Step) {
    println!(
        "==> {} : {} {}",
        step.name,
        step.program,
        step.args.join(" ")
    );
}

/// Ce qu'il est advenu de `step` ; `whole` : en-tête et sortie recueillie
/// compris (étape d'un groupe exécuté sans affichage), sinon seulement la
/// ligne de fin (l'en-tête et la sortie sont déjà affichés).
fn print_outcome(step: &Step, outcome: &Outcome, whole: bool) {
    match outcome {
        Outcome::Skipped(reason) => println!("==> {} : sautée ({reason})", step.name),
        Outcome::NotRun(failed) => {
            println!("==> {} : pas lancée (étape {failed} en échec)", step.name);
        }
        Outcome::Interrupted(failed) => {
            println!("==> {} : interrompue (étape {failed} en échec)", step.name);
        }
        Outcome::Ran {
            output, elapsed, ..
        } => {
            if whole {
                print_header(step);
                print!("{output}");
            }
            println!("==> {} : {}", step.name, timing::seconds(*elapsed));
        }
    }
}

/// Parent d'un processus, lu dans le contenu de `/proc/<pid>/stat`
/// (`pid (nom) état parent …` ; le nom peut contenir des espaces et des
/// parenthèses, d'où la lecture après la dernière `)`).
fn parent_of(stat: &str) -> Option<u32> {
    let (_, after_name) = stat.rsplit_once(')')?;
    after_name.split_whitespace().nth(1)?.parse().ok()
}

/// Descendants de `root` (enfants, petits-enfants…) dans `table`, liste
/// de couples (processus, parent).
fn descendants(table: &[(u32, u32)], root: u32) -> Vec<u32> {
    let mut found = Vec::new();
    let mut parents = vec![root];
    while let Some(parent) = parents.pop() {
        for &(pid, ppid) in table {
            if ppid == parent && !found.contains(&pid) {
                found.push(pid);
                parents.push(pid);
            }
        }
    }
    found
}

/// Table (processus, parent) de tous les processus visibles dans `/proc`.
fn process_table() -> Vec<(u32, u32)> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            let stat = fs::read_to_string(entry.path().join("stat")).ok()?;
            Some((pid, parent_of(&stat)?))
        })
        .collect()
}

/// Envoie `signal` (`-STOP`, `-KILL`) à `pids`.
fn signal(signal: &str, pids: &[u32]) -> io::Result<()> {
    if pids.is_empty() {
        return Ok(());
    }
    Command::new("kill")
        .arg(signal)
        .arg("--")
        .args(pids.iter().map(u32::to_string))
        .stderr(Stdio::null())
        .status()
        .map(|_| ())
}

/// Tue `root` et tous ses descendants (voir [`kill_below`]).
fn kill_tree(root: u32) -> io::Result<()> {
    kill_below(root, true)
}

/// Tue tous les descendants de xtask lui-même, avant l'abandon d'une
/// panique (0.6.8) : une sortie refusée (tuyau fermé, disque plein) fait
/// paniquer `println!`, et `panic = "abort"` laissait alors compilateurs,
/// Miri et QEMU tourner sans parent.
pub fn kill_descendants() -> io::Result<()> {
    kill_below(std::process::id(), false)
}

/// Tue les descendants de `root`, et `root` aussi si `with_root`. Ils
/// sont d'abord tous arrêtés (`SIGSTOP`) jusqu'à ce que l'arbre ne
/// grandisse plus : aucun ne peut plus lancer de processus ni, tué trop
/// tôt, laisser ses enfants rattachés à un autre parent (introuvables) ;
/// puis tous tués.
fn kill_below(root: u32, with_root: bool) -> io::Result<()> {
    let with = |mut found: Vec<u32>| {
        if with_root {
            found.push(root);
        }
        found.sort_unstable();
        found
    };
    let mut tree = with(Vec::new());
    loop {
        signal("-STOP", &tree)?;
        let found = with(descendants(&process_table(), root));
        if found == tree {
            break;
        }
        tree = found;
    }
    signal("-KILL", &tree)
}

/// Fin d'une commande lancée par `run_captured`.
enum Captured {
    /// Terminée d'elle-même : tout ce qu'elle a écrit, et son statut.
    Finished(String, ExitStatus),
    /// Interrompue parce que `stop` a reçu le nom d'une étape en échec.
    Interrupted(&'static str),
    /// Tuée, elle et tous ses descendants, au bout de son délai ; ce
    /// qu'elle avait écrit.
    TimedOut(String),
}

/// Délai d'une étape (0.16.0) : passé, elle est tuée avec tous ses
/// descendants et la porte échoue. Une porte s'était figée quatorze
/// heures (machine mise en veille pendant Miri) sans qu'aucun délai ne la
/// coupe ; mesuré en horloge monotone, le sommeil ne compte pas.
/// Sur 4 cœurs, les scénarios QEMU ont pris au plus 513 s et `miri-cap`,
/// la plus longue étape Miri, 4 465 s (0.15.0) : chaque délai en laisse
/// au moins le double.
pub fn step_limit(name: &str) -> Duration {
    match name {
        "qemu-test" => Duration::from_secs(3600),
        _ if name.starts_with("miri") => Duration::from_secs(9000),
        _ => Duration::from_secs(1800),
    }
}

/// Surveille `pid` pendant `limit` : passé ce délai sans que `done` soit
/// posé, le tue avec tous ses descendants et pose `expired`.
fn watch_deadline(pid: u32, limit: Duration, done: &AtomicBool, expired: &AtomicBool) {
    let start = Instant::now();
    while !done.load(Ordering::Acquire) {
        if start.elapsed() >= limit {
            expired.store(true, Ordering::Release);
            let _ = kill_tree(pid);
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Lance `cmd`, sorties standard et d'erreur dans un même tube (dans
/// l'ordre où le programme les écrit). Si `stop` reçoit un nom d'étape
/// avant la fin, le processus et tous ses descendants (cargo,
/// compilateurs, programmes de test) sont tués (`kill_tree`). Il reste
/// dans le groupe de processus de `xtask` : un Ctrl-C au terminal
/// l'arrête comme les autres étapes.
fn launch_error(err: io::Error) -> io::Error {
    io::Error::other(format!("lancement impossible ({err})"))
}

/// Recopie `reader` dans `sink` au fil de l'eau et rend tout ce qui est
/// passé ; une écriture refusée (disque plein) est une erreur.
fn copy_live(mut reader: impl Read, sink: &mut dyn Write) -> io::Result<String> {
    let mut kept = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            sink.flush()?;
            return Ok(String::from_utf8_lossy(&kept).into_owned());
        }
        sink.write_all(&buf[..n])?;
        sink.flush()?;
        kept.extend_from_slice(&buf[..n]);
    }
}

/// Exécute `cmd`, sortie et erreur réunies, recopiées au fil de l'eau sur
/// la sortie de `check` et gardées. Une écriture refusée arrête l'étape
/// (processus tués) et en fait un échec.
/// Où va la sortie affichée au fil de l'eau : la sortie standard, ou rien
/// sous `cargo test` — elle y passerait outre la capture des tests, et ses
/// faux bilans (`running 2 tests`…) se mêleraient à ceux de `test-host`.
#[cfg(not(test))]
fn live_sink() -> io::StdoutLock<'static> {
    io::stdout().lock()
}

#[cfg(test)]
fn live_sink() -> io::Sink {
    io::sink()
}

fn run_live(mut cmd: Command, limit: Duration) -> io::Result<Captured> {
    let (reader, writer) = io::pipe()?;
    cmd.stdout(writer.try_clone()?).stderr(writer);
    let mut child = cmd.spawn().map_err(launch_error)?;
    drop(cmd);
    let (done, expired) = (AtomicBool::new(false), AtomicBool::new(false));
    let pid = child.id();
    let copied = thread::scope(|scope| {
        scope.spawn(|| watch_deadline(pid, limit, &done, &expired));
        // Le tube se ferme quand tous ceux qui l'ont sont morts, tués au
        // délai compris.
        let copied = copy_live(reader, &mut live_sink());
        done.store(true, Ordering::Release);
        copied
    });
    match copied {
        Ok(output) if expired.load(Ordering::Acquire) => {
            child.wait()?;
            Ok(Captured::TimedOut(output))
        }
        Ok(output) => Ok(Captured::Finished(output, child.wait()?)),
        Err(err) => {
            kill_tree(child.id())?;
            child.wait()?;
            Err(io::Error::other(format!(
                "écriture de la sortie impossible ({err})"
            )))
        }
    }
}

fn run_captured(
    mut cmd: Command,
    stop: &OnceLock<&'static str>,
    limit: Duration,
) -> io::Result<Captured> {
    let start = Instant::now();
    let (mut reader, writer) = io::pipe()?;
    cmd.stdout(writer.try_clone()?).stderr(writer);
    let mut child = cmd.spawn().map_err(launch_error)?;
    // Les extrémités d'écriture gardées par `cmd` doivent être fermées,
    // sinon la lecture n'atteindrait jamais la fin.
    drop(cmd);
    thread::scope(|scope| {
        let read = scope.spawn(move || {
            let mut output = Vec::new();
            reader.read_to_end(&mut output).map(|_| output)
        });
        loop {
            if let Some(status) = child.try_wait()? {
                let output = read.join().expect("lecture de la sortie")?;
                return Ok(Captured::Finished(
                    String::from_utf8_lossy(&output).into_owned(),
                    status,
                ));
            }
            if start.elapsed() >= limit {
                kill_tree(child.id())?;
                child.wait()?;
                let output = read.join().expect("lecture de la sortie")?;
                return Ok(Captured::TimedOut(
                    String::from_utf8_lossy(&output).into_owned(),
                ));
            }
            if let Some(&failed) = stop.get() {
                kill_tree(child.id())?;
                child.wait()?;
                // Tous les processus lancés sont morts : le tube est
                // fermé, la lecture finit.
                let _ = read.join();
                return Ok(Captured::Interrupted(failed));
            }
            thread::sleep(Duration::from_millis(50));
        }
    })
}

/// Exécute les étapes par groupes (`lanes`), les groupes en même temps,
/// chaque groupe arrêté à sa première étape en échec ; si l'une lance
/// QEMU, les variables `BASALTE_*` sont validées avant toute étape. Le
/// premier groupe s'affiche au fil de l'eau ; la sortie des autres (Miri)
/// est recueillie et affichée d'un bloc après lui, encadrée de
/// `==> <étape> : <commande>` et `==> <étape> : <durée>`. Une étape sautée
/// ou pas lancée le dit. Le tableau `==> durées` (étapes exécutées, de la
/// plus coûteuse à la moins coûteuse, puis le temps écoulé de toute la
/// commande) vient ensuite, puis les échecs, un par ligne.
fn run_steps(steps: &[Step], present: Present) -> ExitCode {
    if launches_qemu(steps)
        && let Err(err) = crate::env::process_qemu_settings(true)
    {
        eprintln!("erreur : {err}");
        return ExitCode::FAILURE;
    }
    let start = Instant::now();
    let lanes = lanes(steps);
    let lane_steps =
        |lane: &Vec<usize>| -> Vec<&Step> { lane.iter().map(|&i| &steps[i]).collect() };
    // Nom de la première étape en échec du groupe affiché au fil de l'eau.
    let stop = &OnceLock::new();
    // Le premier groupe jusqu'aux scénarios compris, seul (`steps_before_miri`).
    let first = lanes.first().map_or(&[][..], Vec::as_slice);
    let (before, after) = first.split_at(steps_before_miri(steps, first));
    let mut first_outcomes = run_lane(&lane_steps(&before.to_vec()), present, true, stop);
    let results: Vec<(Vec<usize>, Vec<Outcome>)> = thread::scope(|scope| {
        let background: Vec<_> = lanes
            .iter()
            .skip(1)
            .map(|lane| {
                let lane_steps = lane_steps(lane);
                (
                    lane,
                    scope.spawn(move || run_lane(&lane_steps, present, false, stop)),
                )
            })
            .collect();
        let mut results = Vec::new();
        if !first.is_empty() {
            if let Some(&name) = stop.get() {
                first_outcomes.extend(after.iter().map(|_| Outcome::NotRun(name)));
            } else {
                first_outcomes.extend(run_lane(&lane_steps(&after.to_vec()), present, true, stop));
            }
            results.push((first.to_vec(), first_outcomes));
        }
        for (lane, handle) in background {
            let outcomes = handle.join().expect("groupe d'étapes");
            for (&i, outcome) in lane.iter().zip(&outcomes) {
                print_outcome(&steps[i], outcome, true);
            }
            results.push((lane.clone(), outcomes));
        }
        results
    });
    let mut durations: Vec<(&str, Duration)> = Vec::new();
    let mut failures = Vec::new();
    for (lane, outcomes) in &results {
        for (&i, outcome) in lane.iter().zip(outcomes) {
            if let Outcome::Ran {
                elapsed, failure, ..
            } = outcome
            {
                durations.push((steps[i].name, *elapsed));
                failures.extend(failure.clone());
            }
        }
    }
    for line in timing::table(&durations, start.elapsed()) {
        println!("{line}");
    }
    for failure in &failures {
        eprintln!("{failure}");
    }
    if failures.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Binaries = Binaries { kernel: false };
    const ALL: Binaries = Binaries { kernel: true };

    fn names(binaries: Binaries) -> Vec<&'static str> {
        steps(&[], binaries, Path::new("/w/target"))
            .iter()
            .map(|s| s.name)
            .collect()
    }

    /// Une étape qui dépasse son délai est tuée, elle et ses descendants,
    /// recueillie ou affichée au fil de l'eau (0.16.0 : une porte figée
    /// quinze heures).
    #[test]
    fn a_step_past_its_limit_is_killed_with_its_descendants() {
        let marker = format!("basalte-check-limit-{}", std::process::id());
        let script = format!("sleep 4242 & echo {marker}; sleep 4243; wait");
        let start = Instant::now();
        let mut cmd = Command::new("sh");
        cmd.args(["-c", &script]);
        let stop = OnceLock::new();
        let captured = run_captured(cmd, &stop, Duration::from_millis(500)).unwrap();
        assert!(matches!(&captured, Captured::TimedOut(out) if out.contains(&marker)));
        let mut cmd = Command::new("sh");
        cmd.args(["-c", &script]);
        let live = run_live(cmd, Duration::from_millis(500)).unwrap();
        assert!(matches!(live, Captured::TimedOut(_)));
        assert!(start.elapsed() < Duration::from_secs(30));
        // Aucun `sleep` lancé par les deux étapes ne survit.
        let left = process_table()
            .iter()
            .filter(|(pid, _)| {
                fs::read_to_string(format!("/proc/{pid}/cmdline"))
                    .is_ok_and(|c| c.starts_with("sleep\u{0}424"))
            })
            .count();
        assert_eq!(left, 0, "sleep survivants");
    }

    #[test]
    fn every_step_has_a_limit_longer_than_its_longest_run() {
        assert_eq!(step_limit("qemu-test"), Duration::from_secs(3600));
        assert_eq!(step_limit("miri-cap"), Duration::from_secs(9000));
        assert_eq!(step_limit("clippy-host"), Duration::from_secs(1800));
    }

    #[test]
    fn only_a_plan_with_the_qemu_step_validates_the_qemu_settings() {
        let target = Path::new("/w/target");
        assert!(launches_qemu(&steps(&[], ALL, target)));
        assert!(!launches_qemu(&steps(&[], NONE, target)));
        assert!(!launches_qemu(&[fmt_step()]));
    }

    fn lane_names(steps: &[Step]) -> Vec<Vec<&'static str>> {
        lanes(steps)
            .iter()
            .map(|lane| lane.iter().map(|&i| steps[i].name).collect())
            .collect()
    }

    #[test]
    fn each_miri_crate_runs_beside_the_other_steps_which_keep_their_order() {
        let dirs = ["elf".to_string(), "heap".to_string()];
        let all = steps(&dirs, ALL, Path::new("/w/target"));
        assert_eq!(
            lane_names(&all),
            [
                vec![
                    "fmt",
                    "no-c",
                    "clippy-host",
                    "test-host",
                    "docs",
                    "std-dep",
                    "clippy-kernel",
                    "qemu-test"
                ],
                vec!["miri-elf"],
                vec!["miri-heap"],
            ]
        );
    }

    #[test]
    fn miri_starts_only_after_the_scenarios_which_measure_time() {
        // Vu à 0.5.16 : une trentaine de Miri lancés avec les scénarios
        // portaient le démarrage des bancs de 55 ms à 107-141 ms (cible de
        // 100 ms sous KVM) ; les bancs se mesurent seuls.
        let dirs = ["elf".to_string()];
        let all = steps(&dirs, ALL, Path::new("/w/target"));
        let first = &lanes(&all)[0];
        let n = steps_before_miri(&all, first);
        assert_eq!(all[first[n - 1]].name, "qemu-test");
        assert_eq!(n, first.len());
        // Sans scénarios, Miri part aussitôt.
        assert_eq!(steps_before_miri(&[fmt_step()], &[0]), 0);
    }

    #[test]
    fn without_miri_there_is_a_single_lane() {
        assert_eq!(lane_names(&[fmt_step()]), [["fmt"]]);
        assert!(lanes(&[]).is_empty());
        let only_miri = miri_steps(&["basalte-elf".to_string()], Path::new("/t"));
        assert_eq!(lane_names(&only_miri), [["miri-elf"]]);
    }

    /// Étape factice : `sh -c <script>`.
    fn sh_step(name: &'static str, script: &str) -> Step {
        Step {
            name,
            program: "sh",
            args: vec!["-c".to_string(), script.to_string()],
            needs_libs: false,
            needs_manual: false,
        }
    }

    const PRESENT: Present = Present {
        libs: true,
        manual: true,
    };

    #[test]
    fn a_lane_keeps_each_output_whole_stdout_and_stderr_in_order() {
        let step = sh_step("a", "echo un; echo deux >&2; echo trois");
        let outcomes = run_lane(&[&step], PRESENT, false, &OnceLock::new());
        let [
            Outcome::Ran {
                output, failure, ..
            },
        ] = outcomes.as_slice()
        else {
            panic!("{outcomes:?}")
        };
        assert_eq!(output, "un\ndeux\ntrois\n");
        assert_eq!(*failure, None);
    }

    #[test]
    fn a_live_lane_copies_and_keeps_its_output() {
        // Affichée au fil de l'eau et gardée : ses résultats se comptent.
        let step = sh_step("a", "echo un; echo deux >&2; echo trois");
        let outcomes = run_lane(&[&step], PRESENT, true, &OnceLock::new());
        let [
            Outcome::Ran {
                output, failure, ..
            },
        ] = outcomes.as_slice()
        else {
            panic!("{outcomes:?}")
        };
        assert_eq!(output, "un\ndeux\ntrois\n");
        assert_eq!(*failure, None);
    }

    /// Écrivain qui refuse tout, comme un disque plein.
    struct Full;

    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from_raw_os_error(28))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_refused_write_of_the_live_output_is_a_failure() {
        let mut out = Vec::new();
        assert_eq!(
            copy_live(&b"un\ndeux\n"[..], &mut out).unwrap(),
            "un\ndeux\n"
        );
        assert_eq!(out, b"un\ndeux\n");
        let err = copy_live(&b"un\n"[..], &mut Full).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(28));
    }

    #[test]
    fn a_successful_step_with_incomplete_results_fails() {
        // Code de sortie nul, mais un banc annoncé sans bilan (sortie
        // tronquée, disque plein) : échec nommé, dans les deux modes.
        let cut = sh_step("test-host", "echo 'running 3 tests'; echo 'test a ... ok'");
        let short = sh_step(
            "miri-x",
            "echo 'running 3 tests'; echo 'test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s'",
        );
        let scenarios = sh_step(
            "qemu-test",
            "echo '2 scénarios, 16 à la fois au plus'; echo 'scénario boot ... ok (1,0 s)'",
        );
        for live in [true, false] {
            for step in [&cut, &short, &scenarios] {
                let outcomes = run_lane(&[step], PRESENT, live, &OnceLock::new());
                let [
                    Outcome::Ran {
                        failure: Some(f), ..
                    },
                ] = outcomes.as_slice()
                else {
                    panic!("{}: {outcomes:?}", step.name)
                };
                assert!(f.contains("résultats incomplets"), "{f}");
            }
        }
        // Une étape sans résultats comptés n'est pas touchée.
        let other = sh_step("clippy-host", "true");
        let outcomes = run_lane(&[&other], PRESENT, true, &OnceLock::new());
        assert!(matches!(
            outcomes.as_slice(),
            [Outcome::Ran { failure: None, .. }]
        ));
    }

    #[test]
    fn a_live_lane_still_sees_failures() {
        let (ok, bad) = (sh_step("ok", "true"), sh_step("bad", "exit 2"));
        let outcomes = run_lane(&[&ok, &bad], PRESENT, true, &OnceLock::new());
        let [
            Outcome::Ran {
                output: first,
                failure: None,
                ..
            },
            Outcome::Ran {
                output: second,
                failure: Some(failure),
                ..
            },
        ] = outcomes.as_slice()
        else {
            panic!("{outcomes:?}")
        };
        assert!(first.is_empty() && second.is_empty());
        assert!(failure.contains("étape bad en échec"), "{failure}");
    }

    #[test]
    fn a_failure_in_the_live_lane_is_announced_to_the_other_lanes() {
        let stop = OnceLock::new();
        let (ok, bad) = (sh_step("ok", "true"), sh_step("bad", "exit 2"));
        run_lane(&[&ok, &bad], PRESENT, true, &stop);
        assert_eq!(stop.get(), Some(&"bad"));
        // Un échec dans un groupe recueilli n'arrête personne : en
        // séquence, Miri venait en dernier, après toutes les autres étapes.
        let stop = OnceLock::new();
        run_lane(&[&bad], PRESENT, false, &stop);
        assert_eq!(stop.get(), None);
    }

    #[test]
    fn the_parent_is_read_after_the_command_name_whatever_it_contains() {
        assert_eq!(parent_of("42 (cargo) S 7 42 42 0"), Some(7));
        // Le nom peut contenir espaces et parenthèses.
        assert_eq!(parent_of("43 (a) b (c)) R 12 1 1"), Some(12));
        assert_eq!(parent_of(""), None);
        assert_eq!(parent_of("44 (x) S"), None);
    }

    #[test]
    fn descendants_are_found_at_every_depth_and_nothing_else() {
        // (processus, parent)
        let table = [(2, 1), (3, 2), (4, 3), (5, 1), (6, 4), (7, 99)];
        let mut found = descendants(&table, 2);
        found.sort_unstable();
        assert_eq!(found, [3, 4, 6]);
        assert!(descendants(&table, 6).is_empty());
    }

    #[test]
    fn killing_the_descendants_spares_the_root() {
        // Ce que fait la panique de xtask (0.6.8) : ses descendants
        // tués, lui-même laissé à son abandon.
        let mut shell = Command::new("sh")
            .args(["-c", "sleep 30 & sleep 30 & wait; sleep 30"])
            .spawn()
            .unwrap();
        let root = shell.id();
        let deadline = Instant::now() + Duration::from_secs(5);
        while descendants(&process_table(), root).len() < 2 {
            assert!(Instant::now() < deadline, "enfants pas lancés");
            thread::sleep(Duration::from_millis(20));
        }
        kill_below(root, false).unwrap();
        // `wait` rend la main : le shell vit et lance son dernier `sleep`.
        thread::sleep(Duration::from_millis(300));
        assert!(shell.try_wait().unwrap().is_none(), "racine tuée");
        kill_tree(root).unwrap();
        assert!(!shell.wait().unwrap().success());
    }

    #[test]
    fn a_captured_lane_is_interrupted_with_all_it_started() {
        // `sleep` est un enfant du shell et garde la sortie ouverte : la
        // lecture ne finit vite que si tout le groupe de processus meurt.
        let stop = OnceLock::new();
        let (long, after) = (sh_step("long", "sleep 30 & wait"), sh_step("after", "true"));
        let start = Instant::now();
        let outcomes = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                stop.set("fmt").unwrap();
            });
            run_lane(&[&long, &after], PRESENT, false, &stop)
        });
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{:?}",
            start.elapsed()
        );
        assert_eq!(
            outcomes,
            [Outcome::Interrupted("fmt"), Outcome::NotRun("fmt")]
        );
    }

    #[test]
    fn a_captured_lane_starts_nothing_after_a_failure_elsewhere() {
        let stop = OnceLock::new();
        stop.set("fmt").unwrap();
        let step = sh_step("a", "true");
        assert_eq!(
            run_lane(&[&step], PRESENT, false, &stop),
            [Outcome::NotRun("fmt")]
        );
    }

    #[test]
    fn a_lane_stops_at_its_first_failure_and_says_what_did_not_run() {
        let (ok, bad, after) = (
            sh_step("ok", "true"),
            sh_step("bad", "echo raison; exit 3"),
            sh_step("after", "true"),
        );
        let outcomes = run_lane(&[&ok, &bad, &after], PRESENT, false, &OnceLock::new());
        assert!(matches!(&outcomes[0], Outcome::Ran { failure: None, .. }));
        let Outcome::Ran {
            output, failure, ..
        } = &outcomes[1]
        else {
            panic!("{outcomes:?}")
        };
        assert_eq!(output, "raison\n");
        assert!(failure.as_deref().unwrap().contains("étape bad en échec"));
        assert_eq!(outcomes[2], Outcome::NotRun("bad"));
    }

    #[test]
    fn a_skipped_step_does_not_stop_its_lane() {
        let docs = Step {
            needs_manual: true,
            ..sh_step("docs", "exit 1")
        };
        let after = sh_step("after", "true");
        let none = Present {
            libs: false,
            manual: false,
        };
        let outcomes = run_lane(&[&docs, &after], none, false, &OnceLock::new());
        assert_eq!(outcomes[0], Outcome::Skipped("pas de docs/manual/"));
        assert!(matches!(&outcomes[1], Outcome::Ran { failure: None, .. }));
    }

    #[test]
    fn a_step_that_cannot_start_fails_its_lane() {
        let missing = Step {
            program: "basalte-programme-absent",
            ..sh_step("absent", "")
        };
        let outcomes = run_lane(&[&missing], PRESENT, false, &OnceLock::new());
        let Outcome::Ran { failure, .. } = &outcomes[0] else {
            panic!("{outcomes:?}")
        };
        assert!(failure.as_deref().unwrap().contains("lancement impossible"));
    }

    #[test]
    fn check_runs_fmt_clippy_tests_then_miri_in_order() {
        let names = names(NONE);
        assert_eq!(
            names,
            [
                "fmt",
                "no-c",
                "clippy-host",
                "test-host",
                "docs",
                "std-dep",
                "miri"
            ]
        );
    }

    #[test]
    fn check_adds_the_kernel_lints_and_the_scenarios_when_the_kernel_exists() {
        // Le chargeur n'a plus d'étape ici : Galet a son banc.
        assert_eq!(
            names(ALL),
            [
                "fmt",
                "no-c",
                "clippy-host",
                "test-host",
                "docs",
                "std-dep",
                "miri",
                "clippy-kernel",
                "qemu-test"
            ]
        );
    }

    #[test]
    fn every_cargo_step_but_fmt_is_locked_and_names_the_target_directory() {
        for s in steps(&["elf".to_string()], ALL, Path::new("/w/target")) {
            let args = s.args.join(" ");
            if s.name == "fmt" {
                // `cargo fmt` ne compile rien : ni l'un ni l'autre n'existe.
                assert!(!args.contains("--locked"), "{args}");
                continue;
            }
            assert!(
                args.contains("--locked --target-dir /w/target"),
                "{}: {args}",
                s.name
            );
            // Avant `--` (arguments de cargo, pas du programme lancé).
            let cargo_part = args.split(" -- ").next().unwrap();
            assert!(cargo_part.contains("--locked"), "{}: {args}", s.name);
        }
    }

    #[test]
    fn the_docs_step_runs_the_xtask_docs_command_and_needs_the_manual() {
        let docs = steps(&[], NONE, Path::new("/w/target"))
            .into_iter()
            .find(|s| s.name == "docs")
            .unwrap();
        assert_eq!(
            docs.args.join(" "),
            "run --locked --target-dir /w/target -p xtask -- docs"
        );
        assert!(docs.needs_manual && !docs.needs_libs);
        let others = steps(&[], ALL, Path::new("/w/target"));
        assert!(others.iter().filter(|s| s.needs_manual).count() == 1);
    }

    #[test]
    fn a_step_is_skipped_only_when_what_it_needs_is_missing() {
        let all = steps(&[], ALL, Path::new("/w/target"));
        let by_name = |name: &str| all.iter().find(|s| s.name == name).unwrap().clone();
        let present = Present {
            libs: true,
            manual: true,
        };
        assert_eq!(skip_reason(&by_name("docs"), present), None);
        assert_eq!(skip_reason(&by_name("miri"), present), None);
        let none = Present {
            libs: false,
            manual: false,
        };
        assert!(
            skip_reason(&by_name("docs"), none)
                .unwrap()
                .contains("docs/manual")
        );
        assert!(
            skip_reason(&by_name("miri"), none)
                .unwrap()
                .contains("lib/")
        );
        assert_eq!(skip_reason(&by_name("fmt"), none), None);
    }

    #[test]
    fn a_root_command_runs_in_the_workspace_root() {
        let cmd = root_command("cargo");
        assert_eq!(cmd.get_current_dir(), Some(workspace_root().as_path()));
        assert_eq!(cmd.get_program(), "cargo");
    }

    #[test]
    fn every_step_runs_in_the_workspace_root() {
        // Lancé depuis un sous-dossier, `cargo test` ne viserait que son paquet.
        for step in steps(&["elf".to_string()], ALL, Path::new("/w/target")) {
            let cmd = step_command(&step);
            assert_eq!(
                cmd.get_current_dir(),
                Some(workspace_root().as_path()),
                "{}",
                step.name
            );
            let args: Vec<_> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
            assert_eq!(args, step.args, "{}", step.name);
        }
    }

    /// Workflow d'intégration continue, relatif à la racine. Il installe le
    /// nightly de Miri sous la variable `MIRI_TOOLCHAIN`.
    const CI_WORKFLOW: &str = ".github/workflows/ci.yml";

    #[test]
    fn the_ci_workflow_installs_the_miri_nightly_of_xtask() {
        // Le workflow répète le nom du nightly : il doit rester celui-ci.
        let path = workspace_root().join(CI_WORKFLOW);
        let workflow = fs::read_to_string(&path).unwrap();
        let line = format!("MIRI_TOOLCHAIN: {MIRI_TOOLCHAIN}\n");
        assert_eq!(
            workflow.matches(&line).count(),
            1,
            "{} doit définir une fois {line}",
            path.display()
        );
        // Aucun autre nightly nommé ailleurs dans le fichier.
        assert_eq!(
            workflow.matches("nightly-").count(),
            1,
            "{}",
            path.display()
        );
    }

    #[test]
    fn the_ci_workflow_runs_every_step_of_check() {
        // La CI répartit les étapes de `check` entre plusieurs travaux (les
        // scénarios QEMU seuls sur leur machine) : chacune doit y figurer
        // telle quelle, dossier cible `target`, nightly par sa variable.
        let root = workspace_root();
        let workflow = fs::read_to_string(root.join(CI_WORKFLOW)).unwrap();
        let lib_dirs = lib_crates(&root.join("lib"));
        let all = steps(&lib_dirs, ALL, Path::new("target"));
        assert!(all.iter().any(|s| s.name == "qemu-test"));
        for step in all {
            let command = format!("{} {}", step.program, step.args.join(" "))
                .replace(&format!("+{MIRI_TOOLCHAIN} "), "+$MIRI_TOOLCHAIN ");
            assert!(
                workflow.contains(&command),
                "{CI_WORKFLOW} : étape {} absente ({command})",
                step.name
            );
        }
    }

    #[test]
    fn the_ci_workflow_runs_miri_only_on_tags_and_on_demand() {
        // Dépôt privé, minutes comptées : la matrice Miri ne part qu'aux tags
        // `v*` et à la demande ; lints et QEMU à chaque poussée sur `main`.
        let workflow = fs::read_to_string(workspace_root().join(CI_WORKFLOW)).unwrap();
        for line in [
            "    branches: [main]\n",
            "    tags: ['v*']\n",
            "  pull_request:\n",
            "  workflow_dispatch:\n",
            "  cancel-in-progress: ${{ !startsWith(github.ref, 'refs/tags/') }}\n",
        ] {
            assert!(workflow.contains(line), "{CI_WORKFLOW} : {line}");
        }
        let gate = "    if: startsWith(github.ref, 'refs/tags/v') \
                    || github.event_name == 'workflow_dispatch'\n";
        assert_eq!(workflow.matches(gate).count(), 1, "{CI_WORKFLOW}");
        // La condition garde le travail Miri, et lui seul.
        let miri = workflow.find("\n  miri:\n").expect("travail miri");
        let qemu = workflow.find("\n  qemu:\n").expect("travail qemu");
        let at = workflow.find(gate).unwrap();
        assert!(
            miri < at && at < qemu,
            "{CI_WORKFLOW} : condition hors du travail miri"
        );
        let in_miri = &workflow[miri..qemu];
        assert!(in_miri.contains("miri test"), "{CI_WORKFLOW}");
        assert!(!workflow[..miri].contains("miri test"), "{CI_WORKFLOW}");
        assert!(!workflow[qemu..].contains("miri test"), "{CI_WORKFLOW}");
    }

    #[test]
    fn the_qemu_container_job_lets_git_read_the_checkout_before_dist() {
        // Le travail qemu tourne dans un conteneur en root sur une copie qui
        // appartient à l'utilisateur de la machine hébergée : sans
        // safe.directory, git tient la copie pour « pas un dépôt » et `dist`
        // refuse l'archive. git doit aussi précéder actions/checkout, sinon la
        // copie est téléchargée sans `.git`.
        let workflow = fs::read_to_string(workspace_root().join(CI_WORKFLOW)).unwrap();
        let qemu = &workflow[workflow.find("\n  qemu:\n").expect("travail qemu")..];
        let at = |text: &str| {
            qemu.find(text)
                .unwrap_or_else(|| panic!("{CI_WORKFLOW} : « {text} » absent du travail qemu"))
        };
        let git = at("pacman -Syu --noconfirm --needed git\n");
        let checkout = at("- uses: actions/checkout@v4\n");
        let safe = at("git config --global --add safe.directory \"$GITHUB_WORKSPACE\"\n");
        let probe = at("git diff --name-only --no-renames HEAD --\n");
        let dist = at("run: cargo xtask dist\n");
        assert!(git < checkout && checkout < safe && safe < probe && probe < dist);
    }

    #[test]
    fn miri_is_the_only_step_using_nightly() {
        for s in steps(&["elf".to_string()], ALL, Path::new("/w/target")) {
            let nightly = s.args.iter().any(|a| a.starts_with("+nightly"));
            assert_eq!(nightly, s.name.starts_with("miri"), "{}", s.name);
        }
    }

    fn strings_of(args: &[&str]) -> Vec<String> {
        strings(args)
    }

    #[test]
    fn check_arguments_choose_the_full_check_or_the_changed_files() {
        assert_eq!(mode(&[]), Ok(Mode::Full));
        assert_eq!(
            mode(&strings_of(&["--changed"])),
            Ok(Mode::Changed("HEAD".to_string()))
        );
        assert_eq!(
            mode(&strings_of(&["--changed", "main"])),
            Ok(Mode::Changed("main".to_string()))
        );
        for bad in [
            &["--fast"][..],
            &["main"],
            &["--changed", "--cached"],
            &["--changed", "main", "x"],
        ] {
            let err = mode(&strings_of(bad)).unwrap_err();
            assert!(err.contains("--changed"), "{err}");
        }
    }

    fn step_names(plan: &Plan) -> Vec<&'static str> {
        let libs = vec!["arch".to_string(), "uart16550".to_string()];
        changed_steps(plan, &libs, ALL, Path::new("/w/target"))
            .iter()
            .map(|s| s.name)
            .collect()
    }

    #[test]
    fn an_empty_plan_runs_fmt_and_no_c_only() {
        assert_eq!(step_names(&Plan::default()), ["fmt", "no-c"]);
    }

    #[test]
    fn a_plan_touching_everything_is_the_full_check() {
        let plan = Plan {
            everything: Some("Cargo.lock".to_string()),
            ..Plan::default()
        };
        let libs = vec!["arch".to_string()];
        assert_eq!(
            changed_steps(&plan, &libs, ALL, Path::new("/w/target")),
            steps(&libs, ALL, Path::new("/w/target"))
        );
    }

    #[test]
    fn a_lib_plan_runs_its_packages_only_then_its_targets_and_qemu() {
        let plan = Plan {
            host: vec!["basalte-uart16550".to_string(), "xtask".to_string()],
            miri: vec!["basalte-uart16550".to_string()],
            clippy_kernel: true,
            qemu: true,
            ..Plan::default()
        };
        assert_eq!(
            step_names(&plan),
            [
                "fmt",
                "no-c",
                "clippy-host",
                "test-host",
                "miri-uart16550",
                "clippy-kernel",
                "qemu-test"
            ]
        );
        let all = changed_steps(&plan, &[], ALL, Path::new("/w/target"));
        let args = |name: &str| all.iter().find(|s| s.name == name).unwrap().args.join(" ");
        assert_eq!(
            args("clippy-host"),
            "clippy --locked --target-dir /w/target -p basalte-uart16550 -p xtask \
             --all-targets -- -D warnings"
        );
        assert_eq!(
            args("test-host"),
            "test --locked --target-dir /w/target -p basalte-uart16550 -p xtask"
        );
        assert!(
            args("miri-uart16550")
                .ends_with("test --locked --target-dir /w/target -p basalte-uart16550")
        );
        assert_eq!(
            args("qemu-test"),
            "run --locked --target-dir /w/target -p xtask -- test"
        );
    }

    #[test]
    fn a_manual_plan_runs_fmt_no_c_and_docs() {
        let plan = Plan {
            docs: true,
            ..Plan::default()
        };
        assert_eq!(step_names(&plan), ["fmt", "no-c", "docs"]);
    }

    #[test]
    fn target_lints_follow_the_plan_and_the_existing_crates() {
        let plan = Plan {
            clippy_kernel: true,
            qemu: true,
            ..Plan::default()
        };
        assert_eq!(
            step_names(&plan),
            ["fmt", "no-c", "clippy-kernel", "qemu-test"]
        );
        let none = changed_steps(&plan, &[], NONE, Path::new("/w/target"));
        assert_eq!(
            none.iter().map(|s| s.name).collect::<Vec<_>>(),
            ["fmt", "no-c"]
        );
    }

    #[test]
    fn miri_runs_one_step_per_basalte_prefixed_package_of_each_lib_dir() {
        let dirs = vec!["elf".to_string(), "heap".to_string()];
        let miri: Vec<(&str, Vec<String>)> = steps(&dirs, NONE, Path::new("/w/target"))
            .into_iter()
            .filter(|s| s.name.starts_with("miri"))
            .map(|s| {
                let first = s.args.iter().position(|a| a == "-p").unwrap();
                (s.name, s.args[first..].to_vec())
            })
            .collect();
        assert_eq!(
            miri,
            [
                ("miri-elf", strings_of(&["-p", "basalte-elf"])),
                ("miri-heap", strings_of(&["-p", "basalte-heap"])),
            ]
        );
    }

    #[test]
    fn a_test_too_long_under_miri_runs_in_its_own_step() {
        let miri = miri_steps(&["basalte-paging".to_string()], Path::new("/w/target"));
        let tails: Vec<(&str, String)> = miri
            .iter()
            .map(|s| {
                let first = s.args.iter().position(|a| a == "-p").unwrap();
                (s.name, s.args[first..].join(" "))
            })
            .collect();
        let walk = "physmap::tests::the_walk_decides_like_a_walk_over_every_block";
        assert_eq!(
            tails,
            [
                (
                    "miri-paging",
                    format!("-p basalte-paging -- --exact --skip {walk}")
                ),
                (
                    "miri-paging-walk",
                    format!("-p basalte-paging -- --exact {walk}")
                ),
            ]
        );
        // Les autres paquets : une étape, tous leurs tests.
        let elf = miri_steps(&["basalte-elf".to_string()], Path::new("/w/target"));
        assert_eq!(elf.len(), 1);
        assert!(elf[0].args.ends_with(&strings_of(&["-p", "basalte-elf"])));
    }

    #[test]
    fn each_test_run_alone_under_miri_exists_where_it_is_said_to_be() {
        // Un test renommé ou déplacé ferait tourner une étape vide (et
        // l'autre, avec `--skip`, le reprendrait) : il est cherché dans son
        // fichier.
        for alone in MIRI_ALONE {
            // `<module>::tests::<nom>`, `tests::<nom>` pour un fichier
            // `tests.rs` à la racine du paquet (`basalte-cap`), ou
            // `tests::<sous-module>::<nom>` pour `tests/<sous-module>.rs`.
            let (module, name) = match alone.test.split("::").collect::<Vec<_>>()[..] {
                [module, "tests", name] => (module.to_string(), name),
                ["tests", name] => ("tests".to_string(), name),
                ["tests", sub, name] => (format!("tests/{sub}"), name),
                _ => panic!("{} : <module>::tests::<nom> attendu", alone.test),
            };
            let file = workspace_root()
                .join("lib")
                .join(alone.dir)
                .join("src")
                .join(format!("{module}.rs"));
            let source = fs::read_to_string(&file).unwrap();
            assert!(source.contains(&format!("fn {name}()")), "{}", alone.test);
        }
    }

    #[test]
    fn without_lib_crates_a_single_miri_step_says_it_is_skipped() {
        let miri = miri_steps(&[], Path::new("/w/target"));
        assert_eq!(miri.len(), 1);
        assert_eq!(miri[0].name, "miri");
        assert!(miri[0].needs_libs);
    }
}
