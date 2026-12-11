//! Complétude des résultats d'une étape de `check` (0.6.8) : un code de
//! sortie nul ne suffit pas. Une étape de tests doit annoncer et conclure
//! chacun de ses bancs (`running <n> tests`, puis `test result: ok.` qui
//! en compte `n`), une étape filtrée (`--exact`) doit avoir exécuté
//! chacun de ses tests, et `qemu-test` doit avoir réussi autant de
//! scénarios qu'il en annonce. Une sortie tronquée (disque plein,
//! processus coupé, filtre qui ne trouve rien) est un échec nommé.

use crate::check::Step;

/// Vérifie la sortie complète d'une étape réussie : rien pour une étape
/// sans résultats comptés, sinon l'échec nommé.
pub fn verify(step: &Step, output: &str) -> Result<(), String> {
    if step.name == "test-host" || step.name.starts_with("miri") {
        check_tests(output, filter_counts(&step.args)).map(|_| ())
    } else if step.name == "qemu-test" {
        check_scenarios(output).map(|_| ())
    } else {
        Ok(())
    }
}

/// Bilan d'une ligne `test result: ok. P passed; F failed; I ignored; M
/// measured; X filtered out; …` : [P, F, I, M, X], ou `None` si la ligne
/// n'en est pas une ou n'est pas `ok`.
fn test_result(line: &str) -> Option<[u64; 5]> {
    let rest = line.strip_prefix("test result: ok. ")?;
    let mut counts = [None; 5];
    for part in rest.split("; ") {
        let (n, what) = part.split_once(' ')?;
        let slot = match what {
            "passed" => 0,
            "failed" => 1,
            "ignored" => 2,
            "measured" => 3,
            "filtered out" => 4,
            _ => continue,
        };
        counts[slot] = Some(n.parse().ok()?);
    }
    Some([counts[0]?, counts[1]?, counts[2]?, counts[3]?, counts[4]?])
}

/// Ce que le filtre de libtest d'une étape (ses arguments après `--`)
/// exige : (tests nommés, tests écartés par `--skip`).
pub fn filter_counts(args: &[String]) -> (usize, usize) {
    let Some(at) = args.iter().position(|a| a == "--") else {
        return (0, 0);
    };
    let (mut named, mut skipped) = (0, 0);
    let mut rest = args[at + 1..].iter();
    while let Some(a) = rest.next() {
        if a == "--skip" {
            rest.next();
            skipped += 1;
        } else if !a.starts_with('-') {
            named += 1;
        }
    }
    (named, skipped)
}

/// `running <n> test(s)` → `n`.
fn running(line: &str) -> Option<u64> {
    let rest = line.strip_prefix("running ")?;
    let n = rest
        .strip_suffix(" tests")
        .or_else(|| rest.strip_suffix(" test"))?;
    n.parse().ok()
}

/// Vérifie la sortie d'une étape de tests : chaque banc annoncé est
/// conclu `ok` avec autant de tests exécutés ou ignorés qu'annoncés, aucun
/// en échec, au moins un banc ; `(named, skipped)` du filtre
/// ([`filter_counts`]) : les tests nommés tous exécutés, les écartés tous
/// trouvés. Rend les tests exécutés.
pub fn check_tests(output: &str, (named, skipped): (usize, usize)) -> Result<u64, String> {
    let mut open: Option<u64> = None;
    let (mut benches, mut passed, mut filtered) = (0u64, 0u64, 0u64);
    for line in output.lines() {
        if let Some(n) = running(line) {
            if open.is_some() {
                return Err("banc de tests annoncé sans bilan".into());
            }
            open = Some(n);
        } else if line.starts_with("test result: ") {
            let Some(n) = open.take() else {
                return Err("bilan de tests sans banc annoncé".into());
            };
            let [p, f, i, m, x] = test_result(line)
                .ok_or_else(|| format!("bilan de tests illisible ou en échec : « {line} »"))?;
            if f != 0 || p + i + m != n {
                return Err(format!("bilan incomplet : {n} tests annoncés, « {line} »"));
            }
            benches += 1;
            passed += p;
            filtered += x;
        }
    }
    if open.is_some() {
        return Err("banc de tests annoncé sans bilan (sortie tronquée)".into());
    }
    if benches == 0 {
        return Err("aucun bilan de tests".into());
    }
    if named > 0 && passed != named as u64 {
        return Err(format!(
            "{named} tests nommés, {passed} exécutés (filtre sans effet ?)"
        ));
    }
    if named == 0 && filtered != skipped as u64 {
        return Err(format!(
            "{skipped} tests écartés par --skip, {filtered} filtrés"
        ));
    }
    Ok(passed)
}

/// Vérifie la sortie de `qemu-test` : `<n> scénarios, …` annoncé, puis
/// exactement `n` lignes `scénario <nom> ... ok`, aucune en échec. Rend
/// `n`.
pub fn check_scenarios(output: &str) -> Result<usize, String> {
    let announced = output
        .lines()
        .find_map(|l| {
            let (n, rest) = l.split_once(' ')?;
            (rest.starts_with("scénarios, ") || rest.starts_with("scénario, "))
                .then(|| n.parse::<usize>().ok())
                .flatten()
        })
        .ok_or("nombre de scénarios non annoncé")?;
    let ok = output
        .lines()
        .filter(|l| l.starts_with("scénario ") && l.contains(" ... ok ("))
        .count();
    if ok != announced {
        return Err(format!("{announced} scénarios annoncés, {ok} réussis"));
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BENCH: &str = "running 2 tests\ntest a ... ok\ntest b ... ok\n\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n\n   Doc-tests x\n\nrunning 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";

    #[test]
    fn a_complete_test_output_is_accepted() {
        assert_eq!(check_tests(BENCH, (0, 0)), Ok(2));
        let ignored = BENCH.replace(
            "2 passed; 0 failed; 0 ignored",
            "1 passed; 0 failed; 1 ignored",
        );
        assert_eq!(check_tests(&ignored, (0, 0)), Ok(1));
    }

    #[test]
    fn a_truncated_or_short_test_output_is_refused() {
        // Coupée après l'annonce d'un banc (disque plein, processus tué).
        let cut = &BENCH[..BENCH.find("running 0").unwrap() + 16];
        assert!(check_tests(cut, (0, 0)).is_err());
        // Bilan qui ne compte pas tous les tests annoncés.
        let short = BENCH.replace("2 passed", "1 passed");
        assert!(check_tests(&short, (0, 0)).is_err());
        // Bilan en échec, ou illisible.
        assert!(
            check_tests(
                &BENCH.replace("test result: ok. 2", "test result: FAILED. 2"),
                (0, 0)
            )
            .is_err()
        );
        assert!(
            check_tests(
                &BENCH.replace(
                    "0 failed; 0 ignored; 0 measured; 0 filtered",
                    "1 failed; 0 ignored; 0 measured; 0 filtered"
                ),
                (0, 0)
            )
            .is_err()
        );
        // Rien du tout, ou un bilan sans annonce.
        assert!(check_tests("", (0, 0)).is_err());
        assert!(
            check_tests(
                "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n",
                (0, 0)
            )
            .is_err()
        );
    }

    #[test]
    fn a_filter_must_run_each_named_test() {
        let one = "running 1 test\ntest x ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 202 filtered out; finished in 9.00s\n";
        assert_eq!(check_tests(one, (1, 0)), Ok(1));
        let none = "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 203 filtered out; finished in 0.00s\n";
        assert!(check_tests(none, (1, 0)).is_err());
        // Deux tests écartés : tous deux trouvés, sinon le filtre ment.
        let skip = "running 201 tests\n\ntest result: ok. 200 passed; 0 failed; 1 ignored; 0 measured; 2 filtered out; finished in 9.00s\n";
        assert_eq!(check_tests(skip, (0, 2)), Ok(200));
        assert!(check_tests(skip, (0, 3)).is_err());
        let args: Vec<String> = ["test", "--", "--exact", "--skip", "a", "--skip", "b"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(filter_counts(&args), (0, 2));
        let args: Vec<String> = ["test", "--", "--exact", "tests::x"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(filter_counts(&args), (1, 0));
        assert_eq!(filter_counts(&args[..1]), (0, 0));
    }

    #[test]
    fn every_announced_scenario_must_succeed() {
        let out = "2 scénarios, 16 à la fois au plus\n2 variantes compilées (0,1 s)\nscénario boot ... ok (2,2 s)\n  ipc: x\nscénario panic ... ok (1,0 s)\n";
        assert_eq!(check_scenarios(out), Ok(2));
        let one = "1 scénario, 16 à la fois au plus\nscénario boot ... ok (2,2 s)\n";
        assert_eq!(check_scenarios(one), Ok(1));
        assert!(check_scenarios(&out.replace("scénario panic ... ok (1,0 s)\n", "")).is_err());
        assert!(check_scenarios(&out.replace("panic ... ok", "panic ... FAILED")).is_err());
        assert!(check_scenarios("scénario boot ... ok (2,2 s)\n").is_err());
    }
}
