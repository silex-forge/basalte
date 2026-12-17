//! Cœurs de l'hôte (0.17.1) : l'accélération d'un calcul réparti sur les
//! processeurs de l'invité n'est exigée que si l'hôte peut la donner,
//! c'est-à-dire sous KVM et avec au moins autant de cœurs physiques libres
//! que de processeurs simulés. Sans KVM (TCG) ou sur un hôte partagé (un
//! exécuteur de CI dont on ne maîtrise ni les cœurs réels ni la charge),
//! la mesure est seulement affichée.
//!
//! Tout ce qui se calcule ici part de textes du noyau Linux (`/proc`,
//! `/sys`), lus par `main.rs` : les fonctions restent pures et essayées
//! sur l'hôte.

use std::collections::BTreeSet;

/// Part du temps d'inactivité, en pour cent, au-dessus de laquelle un
/// processeur logique compte comme libre pendant l'échantillon.
pub const IDLE_PERCENT_LEAST: u64 = 80;

/// Liste de processeurs du noyau Linux (`0-3,8,10-11`) ; `None` si un
/// morceau ne se lit pas.
pub fn parse_cpu_list(list: &str) -> Option<Vec<usize>> {
    let list = list.trim();
    if list.is_empty() {
        return Some(Vec::new());
    }
    let mut cpus = Vec::new();
    for part in list.split(',') {
        match part.split_once('-') {
            Some((first, last)) => {
                let (first, last): (usize, usize) = (first.parse().ok()?, last.parse().ok()?);
                if first > last {
                    return None;
                }
                cpus.extend(first..=last);
            }
            None => cpus.push(part.parse().ok()?),
        }
    }
    Some(cpus)
}

/// Processeurs logiques où ce processus peut tourner, d'après la ligne
/// `Cpus_allowed_list` de `/proc/self/status` (le cgroup de `lourd` la
/// restreint).
pub fn allowed_cpus(status: &str) -> Option<Vec<usize>> {
    status
        .lines()
        .find_map(|line| line.strip_prefix("Cpus_allowed_list:"))
        .and_then(parse_cpu_list)
}

/// Temps cumulés d'un processeur logique, lus dans `/proc/stat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuTimes {
    pub cpu: usize,
    pub idle: u64,
    pub total: u64,
}

/// Lignes `cpuN` de `/proc/stat` (pas la ligne `cpu` du total) ; inactif =
/// `idle` + `iowait`.
pub fn cpu_times(stat: &str) -> Vec<CpuTimes> {
    stat.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let cpu = fields.next()?.strip_prefix("cpu")?.parse().ok()?;
            let values: Vec<u64> = fields.filter_map(|f| f.parse().ok()).collect();
            let idle = values.get(3)? + values.get(4).copied().unwrap_or(0);
            Some(CpuTimes {
                cpu,
                idle,
                total: values.iter().sum(),
            })
        })
        .collect()
}

/// Processeurs logiques restés libres (au moins [`IDLE_PERCENT_LEAST`] %
/// d'inactivité) entre deux lectures de `/proc/stat`. Un processeur absent
/// d'une des deux, ou sans temps écoulé, n'est pas libre.
pub fn idle_cpus(before: &[CpuTimes], after: &[CpuTimes]) -> BTreeSet<usize> {
    after
        .iter()
        .filter_map(|a| {
            let b = before.iter().find(|b| b.cpu == a.cpu)?;
            let total = a.total.checked_sub(b.total)?;
            let idle = a.idle.checked_sub(b.idle)?;
            (total > 0 && idle * 100 >= total * IDLE_PERCENT_LEAST).then_some(a.cpu)
        })
        .collect()
}

/// Cœurs physiques libres parmi `allowed` : un cœur compte une fois, quel
/// que soit le nombre de ses processeurs logiques (hyperthreading), et
/// seulement si tous ceux qu'on peut utiliser sont libres. `siblings`
/// donne la liste `thread_siblings_list` d'un processeur (`None` : il est
/// son seul processeur logique).
pub fn free_physical_cores(
    allowed: &[usize],
    idle: &BTreeSet<usize>,
    siblings: impl Fn(usize) -> Option<String>,
) -> usize {
    let allowed_set: BTreeSet<usize> = allowed.iter().copied().collect();
    let mut cores: BTreeSet<Vec<usize>> = BTreeSet::new();
    for &cpu in allowed {
        let core: Vec<usize> = siblings(cpu)
            .and_then(|list| parse_cpu_list(&list))
            .unwrap_or_else(|| vec![cpu])
            .into_iter()
            .filter(|c| allowed_set.contains(c))
            .collect();
        cores.insert(core);
    }
    cores
        .iter()
        .filter(|core| !core.is_empty() && core.iter().all(|c| idle.contains(c)))
        .count()
}

/// L'accélération sur `cpus` processeurs simulés est-elle exigée ? Sous
/// KVM seulement, et si l'hôte a au moins autant de cœurs physiques
/// libres.
pub const fn speedup_required(kvm: bool, free_cores: usize, cpus: usize) -> bool {
    kvm && free_cores >= cpus
}

/// Ligne affichée sous un scénario dont l'accélération n'a pas été exigée.
pub fn speedup_note(kvm: bool, free_cores: usize, cpus: usize) -> String {
    if kvm {
        format!(
            "accélération non exigée : {free_cores} cœurs physiques libres pour {cpus} processeurs simulés"
        )
    } else {
        "accélération non exigée : sans KVM".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cpu_list_reads_ranges_and_singles() {
        assert_eq!(parse_cpu_list("12-15\n"), Some(vec![12, 13, 14, 15]));
        assert_eq!(parse_cpu_list("0,2-3,8"), Some(vec![0, 2, 3, 8]));
        assert_eq!(parse_cpu_list(""), Some(vec![]));
        assert_eq!(parse_cpu_list("3-1"), None);
        assert_eq!(parse_cpu_list("a"), None);
    }

    #[test]
    fn allowed_cpus_come_from_the_status_line() {
        let status = "Name:\txtask\nCpus_allowed:\tf000\nCpus_allowed_list:\t12-15\n";
        assert_eq!(allowed_cpus(status), Some(vec![12, 13, 14, 15]));
        assert_eq!(allowed_cpus("Name:\txtask\n"), None);
    }

    #[test]
    fn cpu_times_skip_the_total_and_count_iowait_as_idle() {
        let stat = "cpu  10 0 10 80 0 0 0 0 0 0\n\
                    cpu0 1 2 3 4 5 6 7 8 0 0\n\
                    cpu12 10 0 0 90 0 0 0 0 0 0\n\
                    intr 1 2 3\n";
        assert_eq!(
            cpu_times(stat),
            vec![
                CpuTimes {
                    cpu: 0,
                    idle: 9,
                    total: 36
                },
                CpuTimes {
                    cpu: 12,
                    idle: 90,
                    total: 100
                },
            ]
        );
    }

    #[test]
    fn a_cpu_is_idle_from_eighty_percent_between_two_samples() {
        let t = |cpu, idle, total| CpuTimes { cpu, idle, total };
        let before = [t(0, 0, 0), t(1, 0, 0), t(2, 0, 0), t(3, 5, 5)];
        let after = [
            t(0, 80, 100),
            t(1, 79, 100),
            t(2, 100, 100),
            t(3, 5, 5),
            t(4, 9, 9),
        ];
        // 1 : trop occupé ; 3 : pas de temps écoulé ; 4 : absent avant.
        assert_eq!(idle_cpus(&before, &after), BTreeSet::from([0, 2]));
    }

    #[test]
    fn a_physical_core_counts_once_and_only_when_all_its_threads_are_idle() {
        // 0 et 8 partagent un cœur, 1 et 9 aussi, 2 est seul.
        let siblings = |cpu: usize| match cpu {
            0 | 8 => Some("0,8\n".to_string()),
            1 | 9 => Some("1,9\n".to_string()),
            _ => None,
        };
        let allowed = [0, 1, 2, 8, 9];
        assert_eq!(
            free_physical_cores(&allowed, &BTreeSet::from([0, 1, 2, 8, 9]), siblings),
            3
        );
        // 9 occupé : le cœur 1-9 n'est pas libre.
        assert_eq!(
            free_physical_cores(&allowed, &BTreeSet::from([0, 1, 2, 8]), siblings),
            2
        );
        // Seul 1 permis sur son cœur : son voisin interdit ne compte pas.
        assert_eq!(free_physical_cores(&[1], &BTreeSet::from([1]), siblings), 1);
    }

    #[test]
    fn the_speedup_is_required_only_under_kvm_with_enough_free_cores() {
        assert!(speedup_required(true, 4, 4));
        assert!(speedup_required(true, 8, 4));
        assert!(!speedup_required(true, 4, 8));
        assert!(!speedup_required(false, 16, 2));
        assert!(speedup_note(false, 16, 2).contains("sans KVM"));
        assert!(speedup_note(true, 4, 8).contains("4 cœurs physiques libres pour 8"));
    }
}
