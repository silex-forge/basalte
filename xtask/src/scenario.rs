//! Scénarios de test QEMU et vérification de la sortie série.

use std::time::{Duration, Instant};

use basalte_apic::{TICK_HZ, WALL_CHECK_TICKS};
use basalte_arch::qemu;

use crate::build::{KernelImage, Package, Variant};
use crate::qemu::MEMORY_MIB;
use crate::runner::{Input, RunEnd, Watch};
use crate::screen::{CAPTURE_TAIL, SCREEN_CAPTURED, SCREEN_HANDED, ScreenCheck, ScreenKind};

/// Code de sortie QEMU après l'écriture de `qemu::EXIT_SUCCESS` sur
/// `isa-debug-exit` (33).
pub const EXIT_SUCCESS: i32 = qemu::exit_status(qemu::EXIT_SUCCESS);
/// Code de sortie QEMU après l'écriture de `qemu::EXIT_FAILURE` sur
/// `isa-debug-exit` (35).
pub const EXIT_FAILURE: i32 = qemu::exit_status(qemu::EXIT_FAILURE);
/// Code de sortie QEMU après une triple faute, avec `-no-reboot` : la
/// demande de redémarrage devient un arrêt ordinaire. Plus aucun scénario
/// ne l'attend depuis que les exceptions sont décrites (0.2.19) ; les tests
/// vérifient qu'il est refusé là où une panique décrite est attendue.
/// Depuis 0.6.20 c'est aussi le code d'un redémarrage voulu
/// ([`EXIT_RESET`]).
pub const EXIT_TRIPLE_FAULT: i32 = 0;

/// Une attente sur la sortie série.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expect {
    /// Une ligne contenant ce texte.
    Contains(String),
    /// Une ligne `memory: <n> MiB usable` avec `min <= n <= max`.
    UsableMib { min: u64, max: u64 },
    /// Une ligne où `text` est suivi immédiatement d'un nombre `>= min`.
    AtLeast { text: &'static str, min: u64 },
    /// Comme `AtLeast`, et la ligne finit exactement par `end`.
    AtLeastEnding {
        text: &'static str,
        min: u64,
        end: &'static str,
    },
    /// Une ligne contenant chacun de ces textes.
    AllOf(Vec<String>),
    /// Une ligne contenant chacun de `texts` et qui finit exactement par
    /// `end` (une adresse attendue n'est pas le début d'une autre).
    EndsWith { texts: Vec<String>, end: String },
    /// Une ligne `frames: <n> free of <m>` avec `min <= n <= m <= max`.
    Frames { min: u64, max: u64 },
    /// Une ligne où chaque texte est suivi immédiatement d'un nombre de sa
    /// plage `[min, max]`.
    NumbersIn(&'static [(&'static str, u64, u64)]),
    /// Chacune de ces attentes, sur des lignes distinctes, dans un ordre
    /// quelconque : les lignes de processus indépendants, entre lesquels
    /// rien n'est promis. La suite des attentes ne reprend qu'après la
    /// dernière.
    AnyOrder(Vec<Expect>),
}

impl Expect {
    fn matches(&self, line: &str) -> bool {
        match self {
            Self::Contains(text) => line.contains(text),
            Self::UsableMib { min, max } => {
                usable_mib(line).is_some_and(|n| (*min..=*max).contains(&n))
            }
            Self::AtLeast { text, min } => number_after(line, text).is_some_and(|n| n >= *min),
            Self::AtLeastEnding { text, min, end } => {
                line.ends_with(end) && number_after(line, text).is_some_and(|n| n >= *min)
            }
            Self::AllOf(texts) => texts.iter().all(|text| line.contains(text)),
            Self::EndsWith { texts, end } => {
                line.ends_with(end.as_str()) && texts.iter().all(|text| line.contains(text))
            }
            Self::Frames { min, max } => frame_counts(line)
                .is_some_and(|(free, total)| *min <= free && free <= total && total <= *max),
            Self::NumbersIn(parts) => parts.iter().all(|(text, min, max)| {
                number_after(line, text).is_some_and(|n| (*min..=*max).contains(&n))
            }),
            Self::AnyOrder(group) => group.iter().any(|e| e.matches(line)),
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::Contains(text) => format!("« {text} »"),
            Self::UsableMib { min, max } => {
                format!("« memory: <n> MiB usable » avec {min} <= n <= {max}")
            }
            Self::AtLeast { text, min } => format!("« {text}<n> » avec n >= {min}"),
            Self::AtLeastEnding { text, min, end } => {
                format!("« {text}<n>{end} » avec n >= {min}")
            }
            Self::AllOf(texts) => {
                let texts: Vec<String> = texts.iter().map(|t| format!("« {t} »")).collect();
                format!("une ligne avec {}", texts.join(" et "))
            }
            Self::EndsWith { texts, end } => {
                let texts: Vec<String> = texts.iter().map(|t| format!("« {t} »")).collect();
                format!("une ligne avec {}, finie par « {end} »", texts.join(" et "))
            }
            Self::Frames { min, max } => {
                format!("« {FRAMES}<n> free of <m> » avec {min} <= n <= m <= {max}")
            }
            Self::NumbersIn(parts) => {
                let parts: Vec<String> = parts
                    .iter()
                    .map(|(text, min, max)| format!("« {text}<n> » avec {min} <= n <= {max}"))
                    .collect();
                format!("une ligne avec {}", parts.join(" et "))
            }
            Self::AnyOrder(group) => {
                let group: Vec<String> = group.iter().map(Self::describe).collect();
                format!("dans un ordre quelconque : {}", group.join(", "))
            }
        }
    }
}

/// Extrait `n` d'une ligne contenant `memory: <n> MiB usable`.
fn usable_mib(line: &str) -> Option<u64> {
    let rest = &line[line.find("memory: ")? + "memory: ".len()..];
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[digits..]
        .starts_with(" MiB usable")
        .then(|| rest[..digits].parse().ok())
        .flatten()
}

/// Ligne des protections du processeur : `cpu: smep smap[ umip], xsave <n>
/// bytes` (UMIP selon le processeur).
pub const CPU_LINE: Expect = Expect::AtLeastEnding {
    text: ", xsave ",
    min: 576,
    end: " bytes",
};

/// Ligne de `bench` : `bench: null call <n> ns, thread switch <n> ns,
/// process switch <n> ns`.
pub const BENCH_LINE: Expect = Expect::NumbersIn(&[
    ("bench: null call ", 1, BENCH_MAX_CALL_NS),
    (" ns, thread switch ", 1, BENCH_MAX_SWITCH_NS),
    (" ns, process switch ", 1, BENCH_MAX_SWITCH_NS),
]);
/// Ligne de `bench` : `bench: ipc round trip <n> ns` (aller-retour d'un
/// message de 8 octets sans poignée vers un enfant en `reply_receive`).
pub const BENCH_IPC_LINE: Expect =
    Expect::NumbersIn(&[("bench: ipc round trip ", 1, BENCH_MAX_SWITCH_NS)]);
/// Ligne d'`ipc-bench` : `ipc: round trip <n> ns (median of 100000, kpti
/// <on|off>, pcid <on|off>, ibpb <on|absent>)` ; médiane de 100 000
/// appels, bornée comme les autres mesures (sans KVM, écrite mais non
/// interprétée).
pub const IPC_ROUND_TRIP_LINE: Expect = Expect::NumbersIn(&[
    ("ipc: round trip ", 1, BENCH_MAX_SWITCH_NS),
    (" ns (median of ", 100_000, 100_000),
]);
/// Ligne d'`ipc-bench` : `ipc: revoke <n> ns per handle (1000 handles)`,
/// coût d'`endpoint_revoke` par poignée vidée (N15).
pub const IPC_REVOKE_LINE: Expect = Expect::NumbersIn(&[
    ("ipc: revoke ", 1, BENCH_MAX_CALL_NS),
    (" ns per handle (", 1_000, 1_000),
]);
/// Ligne d'`ipc-bench` : `ipc: direct switches <d> of 200000`, bascules
/// de la série mesurée faites par passage direct (compteur du noyau, pas
/// l'horloge) ; au moins 99 % exigés : le chemin rapide coupé en donne 0
/// (relecture finale du jalon 1.6, I3).
pub const IPC_DIRECT_LINE: Expect = Expect::NumbersIn(&[
    ("ipc: direct switches ", 198_000, 200_000),
    (" of ", 200_000, 200_000),
]);
/// Lignes de `bench-trace` des deux appels qui basculent : au plus 1 %
/// des 10 000 passages par l'élection (`slow`) ; le chemin rapide coupé
/// les y fait tous passer (relecture finale du jalon 1.6, I3).
pub const TRACE_CALL_LINE: Expect =
    Expect::NumbersIn(&[("trace: call ", 10_000, 10_000), (" passes (", 0, 100)]);
pub const TRACE_REPLY_RECEIVE_LINE: Expect = Expect::NumbersIn(&[
    ("trace: reply_receive ", 10_000, 10_000),
    (" passes (", 0, 100),
]);
/// Bornes larges des mesures de `bench` (avec ou sans KVM) : une mesure
/// nulle ou absurde échoue ; les valeurs se lisent dans la sortie.
pub const BENCH_MAX_CALL_NS: u64 = 100_000;
pub const BENCH_MAX_SWITCH_NS: u64 = 1_000_000;
/// Coût des primitives spéculatives (fonctionnalité `bench`) : chacune en
/// ns ou `absent` ; `cr3` toujours mesuré.
pub const SPEC_COST_LINE: Expect = Expect::AtLeast {
    text: ", cr3 ",
    min: 1,
};
/// Ligne du scénario `budget` : `budget: <n> ms of cpu in 1000 ms,
/// throttled <k> times`. 20 ms par 100 ms pendant 1 s : 200 ms attendues ;
/// budget ignoré, `n` ≈ 1000 ; groupe jamais rendu, `n` ≤ 20. Une mise en
/// attente par période au moins (dix périodes, les deux bords exceptés).
pub const BUDGET_LINE: Expect = Expect::NumbersIn(&[
    ("budget: ", 150, 260),
    (" ms of cpu in ", 1000, 1000),
    (" ms, throttled ", 8, u64::MAX),
]);

/// Ligne du scénario `irq-storm` : `irq-storm: 10001 triggers, <s>
/// signals, one per ack`. 10 000 déclenchements d'affilée puis un dernier,
/// le serveur au repos : au moins deux signaux (le premier, le dernier),
/// au plus un par déclenchement.
pub const IRQ_STORM_LINE: Expect =
    Expect::NumbersIn(&[("irq-storm: ", 10_001, 10_001), (" triggers, ", 2, 10_001)]);
/// Lignes d'`irq-storm` (0.6.13, relecture m5 ; 0.6.6, S1) : `irq-storm:
/// stuck line throttled to <n> interrupts in <t> ticks, init ran <l>
/// loops beside it`, puis `irq-storm: driver killed during the storm,
/// then <s> strays in <t> ticks`. Une ligne coincée par un pilote qui
/// n'acquitte jamais : au plus deux interruptions par battement (22 en 10
/// battements, 42 en 20), `init` avance à côté (100 tours au moins), tue
/// le pilote, et la ligne devenue parasite reste bornée. Jusqu'à 0.6.12
/// la ligne exigeait au moins 100 interruptions, et aucun fil n'avançait
/// pendant la tempête.
pub const IRQ_STUCK_LINE: Expect = Expect::NumbersIn(&[
    ("irq-storm: stuck line throttled to ", 5, 42),
    (" interrupts in ", 10, 20),
    (" ticks, init ran ", 100, u64::MAX),
]);
pub const IRQ_KILLED_LINE: Expect = Expect::NumbersIn(&[
    ("irq-storm: driver killed during the storm, then ", 1, 42),
    (" strays in ", 10, 20),
]);
/// Ligne du noyau quand la région du journal préservé est prise (0.6.17).
pub const DMESG_PRESERVED: &str = "dmesg: preserved in a 64 KiB region kept by the loader";
/// Ligne du scénario `dmesg` : `dmesg-test: region read back as the loader
/// will, <n> bytes from the banner to the last line`. Au moins les 300
/// octets des premières lignes du démarrage, au plus la zone de texte.
pub const DMESG_READ_BACK: Expect = Expect::NumbersIn(&[(
    "dmesg-test: region read back as the loader will, ",
    300,
    65_472,
)]);
/// Ligne du scénario `dmesg-panic`, écrite par le gestionnaire de panique
/// du noyau de test après relecture de la région.
pub const DMESG_PANIC_KEPT: &str =
    "dmesg-test: panic flag set, message and place kept in the region";
/// Ligne d'`irq-storm` (0.6.13) : l'acquittement relâche aussitôt le
/// vecteur étranglé.
pub const IRQ_ACK_LINE: &str = "irq-storm: ack released the throttled vector at once";
/// Ligne d'`irq-storm` (0.6.13, relecture s1) : quatre vecteurs étrangers
/// levés depuis l'anneau 3, comptés et clos.
pub const IRQ_FOREIGN_LINE: &str =
    "irq-storm: 4 foreign vectors counted and closed (255, 32, 17, 21)";
/// Ligne du scénario `interrupt-17` (0.6.13, relecture s1) : cinq vecteurs
/// étrangers levés dans le noyau, comptés et clos.
pub const INTERRUPT_17_LINE: &str =
    "interrupt-17: 5 foreign vectors counted and closed (17, 21, 16, 32, 255)";

/// Début de la ligne du noyau qui compte les trames de l'allocateur :
/// `frames: <n> free of <m>`.
pub const FRAMES: &str = "frames: ";

/// `(n, m)` d'une ligne contenant `frames: <n> free of <m>`.
fn frame_counts(line: &str) -> Option<(u64, u64)> {
    let free = number_after(line, FRAMES)?;
    let marker = format!("{FRAMES}{free} free of ");
    Some((free, number_after(line, &marker)?))
}

/// Nombre écrit juste après la première occurrence de `text` dans `line`.
fn number_after(line: &str, text: &str) -> Option<u64> {
    let rest = &line[line.find(text)? + text.len()..];
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..digits].parse().ok()
}

/// Un scénario : comment construire l'ESP et ce qu'on attend de la sortie.
#[derive(Debug, Clone)]
pub struct Scenario {
    pub name: &'static str,
    /// Ce que le scénario prouve, en une ligne (`cargo xtask test --list`).
    pub purpose: &'static str,
    pub kernel_features: &'static [&'static str],
    /// Fonctionnalités du chargeur ; vide : le chargeur commun à tous les
    /// scénarios (`selftest` : bilan des pages après un échec du chargement).
    pub boot_features: &'static [&'static str],
    pub kernel_image: KernelImage,
    pub expects: Vec<Expect>,
    /// Code de sortie QEMU attendu ; `None` : QEMU est tué [`GRACE`] après
    /// que les attentes sont satisfaites (voir [`Monitor`]).
    pub exit_code: Option<i32>,
    /// Textes interdits : le scénario échoue si l'un d'eux apparaît ; QEMU
    /// est alors arrêté aussitôt.
    pub forbids: Vec<&'static str>,
    /// (texte, n) : `texte` est interdit dans la sortie reçue avant l'envoi
    /// de `input[n]` (dans toute la sortie si ce texte n'a jamais été
    /// envoyé) ; il peut apparaître ensuite.
    pub forbids_before_input: &'static [(&'static str, usize)],
    /// Textes envoyés dans l'ordre sur l'entrée de QEMU, chacun quand son
    /// déclencheur apparaît après l'envoi du précédent (et son attente
    /// écoulée).
    pub input: Vec<Input>,
    /// (texte, n) : le scénario échoue si `texte` apparaît plus de `n` fois.
    pub max_count: &'static [(&'static str, usize)],
    /// Mémoire de la machine virtuelle, en Mio (`-m`) : [`MEMORY_MIB`]
    /// partout, sauf `big-memory`.
    pub memory_mib: u32,
    /// Propriétés ajoutées au modèle de processeur de QEMU (`-cpu`) : vide
    /// partout, sauf `no-x2apic` (`x2apic=off`).
    pub cpu_flags: &'static [&'static str],
    /// Processeurs de la machine (`-smp` de QEMU) ; vide : un seul.
    pub smp: &'static str,
    /// Options de machine ajoutées à `-machine q35` (`,` puis ce texte) ;
    /// vide : aucune.
    pub machine: &'static str,
    /// Périphériques ajoutés à la machine (`-device` de QEMU) : aucun
    /// partout, sauf `virtio-probe`.
    pub devices: &'static [&'static str],
    /// Scénario lent : lancé seulement par `cargo xtask test --slow`.
    pub slow: bool,
    /// Scénario sensible au temps (sa vérification dépend de la vitesse de
    /// la machine) : exécuté seul, jamais en même temps qu'un autre, quel
    /// que soit le nombre de tâches (`parallel::schedule`).
    pub serial: bool,
    /// Délai propre au scénario ; `None` : le délai commun.
    pub timeout: Option<Duration>,
    /// Capture de l'écran et comparaison aux lignes du port série.
    pub screen: Option<ScreenCheck>,
    /// Intervalle chronométré à l'horloge de l'hôte entre deux lignes
    /// (`tick-wall` seulement).
    pub wall: Option<WallCheck>,
}

/// Bascule vers le moniteur de QEMU, et retour, sur un port série
/// `mon:stdio` (`Ctrl-A c`).
pub const MONITOR_TOGGLE: &str = "\x01c";

impl Scenario {
    /// Vrai si une entrée du scénario passe par le moniteur de QEMU
    /// ([`MONITOR_TOGGLE`]), ou si son écran est capturé (par le
    /// moniteur) : le port série est alors `mon:stdio`.
    pub fn uses_monitor(&self) -> bool {
        self.screen.is_some() || self.input.iter().any(|i| i.text.contains(MONITOR_TOGGLE))
    }

    /// Entrées du scénario, suivies de la capture de son écran dans
    /// `shot` s'il en demande une : sur la ligne `after`, le moniteur
    /// reçoit `screendump`, puis la commande dont le résultat
    /// ([`SCREEN_CAPTURED`]) dit que la capture est écrite ; le port série
    /// reçoit ensuite `release`.
    pub fn inputs_with_capture(&self, shot: &std::path::Path) -> Vec<Input> {
        let mut inputs = self.input.clone();
        if let Some(check) = &self.screen {
            let text = format!(
                "{MONITOR_TOGGLE}screendump {}{CAPTURE_TAIL}{MONITOR_TOGGLE}{}",
                shot.display(),
                check.release
            );
            // `Input` porte des textes statiques ; celui-ci dépend du
            // dossier de construction : il est gardé jusqu'à la fin du
            // processus, une fois par scénario exécuté.
            // Un écran plein défile à chaque ligne, celle de `after`
            // comprise, et le noyau écrit sur le port série avant de
            // dessiner : sur un hôte lent (émulation pure), la capture
            // prise aussitôt tombe au milieu du défilement. Le noyau est
            // alors au repos : on lui laisse le temps de finir.
            let settle = match check.kind {
                ScreenKind::Lines(_) => FULL_SCREEN_SETTLE,
                _ => Duration::ZERO,
            };
            inputs.push(
                Input::on(check.after, Box::leak(text.into_boxed_str())).after_waiting(settle),
            );
        }
        inputs
    }
}

/// Intervalle entre la réception de la première ligne contenant `from` et
/// celle de la première ligne suivante contenant `to`, mesuré à l'horloge
/// de l'hôte, qui doit tenir entre `min` et `max`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WallCheck {
    pub from: &'static str,
    pub to: String,
    pub min: Duration,
    pub max: Duration,
}

/// Vérifie que les attentes sont satisfaites dans l'ordre, ligne par ligne.
pub fn check_output(output: &str, expects: &[Expect]) -> Result<(), String> {
    let mut progress = Progress::default();
    for line in output.lines() {
        progress.line(expects, line);
    }
    match progress.missing(expects) {
        None => Ok(()),
        Some(missing) => Err(format!("attente non satisfaite (dans l'ordre) : {missing}")),
    }
}

/// Avancement dans les attentes d'un scénario, ligne après ligne : la
/// seule règle, pour [`check_output`] comme pour [`Monitor`].
#[derive(Default)]
struct Progress {
    /// Attentes déjà satisfaites.
    met: usize,
    /// Membres déjà vus de l'attente courante, si elle est un groupe
    /// [`Expect::AnyOrder`].
    seen: Vec<bool>,
}

impl Progress {
    /// Présente `line` à l'attente courante ; vrai si elle vient d'être
    /// satisfaite.
    fn line(&mut self, expects: &[Expect], line: &str) -> bool {
        let done = match expects.get(self.met) {
            None => return false,
            Some(Expect::AnyOrder(group)) => {
                self.seen.resize(group.len(), false);
                // Une ligne ne sert qu'un membre : le premier pas encore vu.
                if let Some(i) = (0..group.len()).find(|&i| !self.seen[i] && group[i].matches(line))
                {
                    self.seen[i] = true;
                }
                self.seen.iter().all(|seen| *seen)
            }
            Some(e) => e.matches(line),
        };
        if done {
            self.met += 1;
            self.seen.clear();
        }
        done
    }

    /// Première attente non satisfaite, décrite ; d'un groupe, seulement
    /// ses membres jamais vus.
    fn missing(&self, expects: &[Expect]) -> Option<String> {
        match expects.get(self.met)? {
            Expect::AnyOrder(group) => {
                let unseen: Vec<String> = group
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !self.seen.get(*i).copied().unwrap_or(false))
                    .map(|(_, e)| e.describe())
                    .collect();
                Some(unseen.join(", "))
            }
            e => Some(e.describe()),
        }
    }
}

/// La sonde de lecture du noyau ([`KERNEL_PROBE`]) doit avoir fauté comme
/// le mode des tables l'exige : page absente de la vue utilisateur après
/// `cpu: kpti on`, présente et réservée au superviseur après `cpu: kpti
/// off`. Rend l'écart, s'il y en a un.
pub fn kernel_probe_mismatch(output: &str) -> Option<String> {
    let mut isolated = None;
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix(KPTI_LINE) {
            isolated = Some(rest.starts_with("on"));
        } else if let Some(how) = line.strip_prefix(KERNEL_PROBE) {
            let wanted = match isolated {
                Some(true) => "not present)",
                Some(false) => "protection)",
                None => {
                    return Some("sonde de lecture du noyau avant la ligne « cpu: kpti »".into());
                }
            };
            if how != wanted {
                return Some(format!(
                    "sonde de lecture du noyau : « {how} » au lieu de « {wanted} »"
                ));
            }
        }
    }
    None
}

/// Vrai si la sortie contient `panic:` alors qu'aucune attente ne l'annonce.
pub fn has_unexpected_panic(output: &str, expects: &[Expect]) -> bool {
    const PANIC: &str = "panic:";
    output.contains(PANIC)
        && !expects.iter().any(|e| match e {
            Expect::Contains(t) => t.contains(PANIC),
            Expect::AllOf(texts) | Expect::EndsWith { texts, .. } => {
                texts.iter().any(|t| t.contains(PANIC))
            }
            _ => false,
        })
}

/// Verdict d'un scénario : attentes, panique inattendue, textes interdits
/// (partout, ou avant un envoi), code de sortie. `sent_at` donne, pour
/// chaque texte de `input` envoyé, la longueur de la sortie reçue avant lui.
pub fn verdict(
    scenario: &Scenario,
    output: &str,
    end: &RunEnd,
    sent_at: &[usize],
) -> Result<(), String> {
    // Un texte interdit est le diagnostic le plus précis : il passe avant
    // le délai dépassé et explique l'arrêt immédiat (`RunEnd::Stopped`).
    if let Some(text) = scenario.forbids.iter().find(|t| output.contains(*t)) {
        // La ligne qui le porte : laquelle des vérifications a échoué.
        let line = output.lines().find(|l| l.contains(*text)).unwrap_or(text);
        return Err(format!(
            "texte interdit présent : « {text} » (ligne « {line} »)"
        ));
    }
    match end {
        RunEnd::TimedOut => return Err("délai dépassé".to_string()),
        RunEnd::Stopped => {
            return Err("exécution arrêtée sans texte interdit dans la sortie".to_string());
        }
        RunEnd::Exited(_) | RunEnd::Matched => {}
    }
    if has_unexpected_panic(output, &scenario.expects) {
        return Err("panique inattendue dans la sortie".to_string());
    }
    for (text, input) in scenario.forbids_before_input {
        let before = sent_at
            .get(*input)
            .map_or(output, |&at| output.get(..at).unwrap_or(output));
        if before.contains(text) {
            return Err(format!(
                "texte interdit avant l'envoi n° {input} présent : « {text} »"
            ));
        }
    }
    if let Some((text, max)) = scenario
        .max_count
        .iter()
        .find(|(text, max)| output.matches(text).count() > *max)
    {
        return Err(format!("« {text} » apparaît plus de {max} fois"));
    }
    check_output(output, &scenario.expects)?;
    if let Some(err) = kernel_probe_mismatch(output) {
        return Err(err);
    }
    if let Some(expected) = scenario.exit_code
        && *end != RunEnd::Exited(expected)
    {
        return Err(format!("code de sortie attendu {expected}, obtenu {end:?}"));
    }
    Ok(())
}

/// Code de sortie de QEMU (`-no-reboot`) quand la machine se
/// réinitialise : le même qu'après une triple faute, d'où la ligne que
/// chaque scénario de diagnostic exige avant.
pub const EXIT_RESET: i32 = EXIT_TRIPLE_FAULT;
/// Lignes du noyau d'essai `trial-deadline` (0.42.0), échéance raccourcie.
const TRIAL_ARMED_SHORT: &str = "diagnostic: trial deadline 8 s";
const TRIAL_REACHED: &str = "diagnostic: trial deadline reached";
/// Dite par un cœur qui attend, pas par sa minuterie (0.42.1).
const TRIAL_REACHED_WAITING: &str =
    "diagnostic: trial deadline reached while waiting for a core, warm reboot";
/// Ligne du noyau en démarrage de diagnostic.
pub const DIAGNOSTIC_ON: &str =
    "diagnostic: on, warm reboot 10 s after rest, at once after a panic";
/// Dernière ligne avant le redémarrage qui suit une panique.
pub const DIAGNOSTIC_PANIC: &str = "diagnostic: warm reboot after a panic";
/// Dernière ligne avant le redémarrage qui suit le repos.
pub const DIAGNOSTIC_REST: &str = "diagnostic: warm reboot 10 s after rest";
/// Ligne du noyau quand aucune réinitialisation n'a pris.
pub const DIAGNOSTIC_STUCK: &str = "diagnostic: the machine did not reboot";
/// Début de la bannière du noyau (`silex <version>`), sa première ligne.
pub const KERNEL_BANNER: &str = "silex ";
/// Traces du tout début du noyau (0.6.29), chacune écrite **avant**
/// l'étape qu'elle nomme : sur une machine sans port série, la dernière
/// ligne visible est celle de l'étape qui n'a pas fini.
pub const START_LOWER_HALF: &str = "start: dropping the firmware's lower half";
pub const START_CPU: &str = "start: checking the processor";
pub const START_CONTRACT: &str = "start: reading the boot contract";
/// Ligne d'une panique survenue pendant l'écriture d'une panique : l'écran
/// n'est plus touché, le journal et le port série reçoivent la suite.
pub const SCREEN_GIVEN_UP: &str = "panic: nested, screen given up";
/// Panique du contrôle de démarrage quand la minuterie ne bat pas (scénario
/// `no-tick`) : attente bornée à une seconde du TSC, aucun battement servi.
/// Attente avant de capturer un écran plein, qui défile encore quand sa
/// dernière ligne paraît sur le port série.
pub const FULL_SCREEN_SETTLE: Duration = Duration::from_secs(2);
/// Ligne du contrôle des battements sur un hôte chargé (0.7.16).
pub const TICKS_LOST: &str = "windows, ticks lost to a busy host (shortest gap ";
pub const NO_TICK: &str = "panic: timer: no tick after 1000000 us (0 of 10 served at 1000 Hz)";
/// Ligne du noyau de test `selftest-panic-hold` : la panique est écrite,
/// il attend un octet sur le port série avant d'arrêter QEMU.
pub const PANIC_HOLD: &str = "panic-hold: waiting";
/// Ligne d'état que l'`init` de distribution dessine sur la dernière
/// rangée de l'écran (`user/status`, `STATUS`).
pub const DIST_STATUS: &str = "status: checks passed, system at rest";
/// Ligne suivante du même noyau, sur le port série seul : [`PANIC_HOLD`]
/// est dessinée, l'hôte peut capturer l'écran.
pub const PANIC_CAPTURE: &str = "panic-hold: capture";
/// Capture de l'écran d'une panique tenue : sur [`PANIC_CAPTURE`], l'écran
/// porte tout jusqu'à [`PANIC_HOLD`] ; un octet libère ensuite le noyau.
const PANIC_SCREEN: ScreenCheck = ScreenCheck {
    after: PANIC_CAPTURE,
    kind: ScreenKind::Panic(PANIC_HOLD),
    release: "g",
};

/// Délai de grâce d'un scénario sans code de sortie attendu : une fois ses
/// attentes satisfaites, la sortie est encore lue pendant ce délai, où un
/// texte interdit (un `init: all checks passed` après un refus) fait encore échouer.
pub const GRACE: Duration = Duration::from_secs(2);

/// Début de la ligne qu'écrit le micrologiciel (OVMF) quand l'application
/// qu'il a lancée lui rend la main avec une erreur (`LOAD_ERROR` pour le
/// chargeur) : la vraie fin d'un démarrage refusé, après laquelle le
/// chargeur n'écrit plus rien.
/// Titre du menu de démarrage de Galet (`galet_bootmenu::MENU_TITLE`) :
/// sans autre système inscrit, le chargeur démarre le noyau sans menu, et
/// ce titre est interdit dans la sortie des scénarios du noyau.
pub const MENU_TITLE: &str = "Silex boot menu";

/// Suit la sortie d'une exécution vérifiée ligne par ligne, sans jamais la
/// relire en entier, et décide quand l'arrêter : tout de suite si une ligne
/// contient un texte interdit (`forbids`), quel que soit le scénario ;
/// après le délai de grâce [`GRACE`] quand les attentes sont satisfaites,
/// dans l'ordre, et que le scénario n'attend pas de code de sortie (QEMU ne
/// finirait pas de lui-même). Le verdict reste celui de [`verdict`], sur la
/// sortie complète.
pub struct Monitor<'a> {
    scenario: &'a Scenario,
    /// Avancement dans les attentes (même règle que [`check_output`]).
    progress: Progress,
}

impl<'a> Monitor<'a> {
    pub fn new(scenario: &'a Scenario) -> Self {
        Self {
            scenario,
            progress: Progress::default(),
        }
    }

    /// Décision après la ligne `line`.
    pub fn line(&mut self, line: &str) -> Watch {
        if self.scenario.forbids.iter().any(|text| line.contains(text)) {
            return Watch::Stop;
        }
        let expects = &self.scenario.expects;
        if self.progress.line(expects, line)
            && self.progress.met == expects.len()
            && self.scenario.exit_code.is_none()
        {
            return Watch::StopAfter(GRACE);
        }
        Watch::Continue
    }
}

/// Ligne du noyau : l'alias du trou VGA (`0xA0000`, jamais de la mémoire
/// vive) n'est pas dans la projection physique.
pub const NON_RAM_UNMAPPED: &str = "paging: physmap excludes non-RAM (0xa0000 unmapped)";

/// Ligne du noyau : carte tronquée, le contrôle de `0xA0000` est sauté
/// (une région de mémoire vive qui le contenait a pu être perdue).
pub const NON_RAM_SKIPPED_TRUNCATED: &str = "paging: physmap non-RAM check skipped (map truncated)";

/// Ligne du noyau : la première et la dernière page de chaque région
/// `Usable` sont dans la projection physique.
pub const USABLE_MAPPED: &str = "paging: usable regions mapped";

/// Ligne du noyau : le chargeur a rendu `Reserved` des régions de mémoire
/// vive que la projection physique ne couvrait pas.
pub const UNMAPPED_RESERVED: &str = "memory: unmapped regions reserved";

/// Début de la ligne du noyau qui compte les pages dont l'alias dans la
/// projection physique a été contrôlé : `paging: physmap aliases checked
/// (<n> pages)`.
pub const ALIASES_CHECKED: &str = "paging: physmap aliases checked (";

/// Pages contrôlées au moins : une par segment du noyau (texte, données
/// constantes, données) et chacune de la pile.
pub const MIN_ALIAS_PAGES: u64 = 3 + basalte_boot_info::KERNEL_STACK_PAGES;

/// Ligne du noyau : l'autotest du tas a réussi.
pub const HEAP_OK: &str = "heap: ok";

/// Ligne de l'autotest des trappes (`int3` attrapé et repris).
pub const TRAPS_OK: &str = "traps: ok";
/// Ligne du masquage des IOAPIC (jalon 1.4) : q35 en a un, de 24
/// broches, que l'OVMF laisse toutes masquées.
pub const IOAPIC_MASKED: &str = "ioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)";
/// Même ligne quand le noyau a d'abord démasqué la broche 23 (scénario
/// `ioapic-unmasked`), comme un micrologiciel qui l'aurait laissée active.
pub const IOAPIC_ONE_UNMASKED: &str = "ioapic: 24 pins masked (1 IOAPIC, 1 found unmasked)";
/// Ligne de l'autotest de la racine des périphériques (0.4.12) : l'ECAM
/// de q35, que l'OVMF marque `EfiReservedMemoryType` et que la MCFG
/// désigne, est dérivable ; la mémoire réservée par le micrologiciel hors
/// de l'ECAM (de la mémoire vive sous 256 Mio ou 8 Gio, et la plage de
/// `0xFEFFC000`) est refusée, première et dernière page.
pub const ECAM_DERIVABLE: Expect = Expect::AtLeastEnding {
    text: "devices: ECAM 0xe0000000-0xf0000000 derivable (1 range), ",
    min: 2,
    end: " reserved firmware ranges refused",
};
/// Ligne de la copie des tables ACPI pour `init` (jalon 1.7, N10) :
/// `acpi: <n> tables copied for init (<octets> bytes)`.
pub const ACPI_COPY_LINE: &str = " tables copied for init (";
/// Ligne du noyau pour une table ACPI sautée (malformée ou dans la
/// mémoire distribuable) : aucune sur `q35`.
pub const ACPI_SKIPPED: &str = "acpi: table at ";
/// Ligne de la sonde `acpi-ro` de l'`init` de test (jalon 1.7, N10) : la
/// copie reçue à l'indice 7, projetée en lecture, relue par
/// `basalte-acpi` (APIC local de `q35`), projection inscriptible refusée.
pub const ACPI_RO_LINE: &str =
    " tables copied, MADT local APIC at 0xfee00000, writable map refused";
/// Début de la ligne d'`init` quand `pong` meurt d'une faute : suivie de
/// l'adresse de l'instruction fautive (K4, depuis 0.6.33), puis de
/// `, restarting`.
pub const PONG_CRASHED: &str = "init: pong crashed at 0x";
pub const GIVING_UP: &str = "failed, giving up";
/// Ligne d'`init` quand `pong` est sorti de lui-même avec un code non nul
/// (scénario `services`, deuxième arrêt).
/// V2, manifeste des sondes : aucun service relançable, `init` ferme ses
/// dix capacités de départ (indices 2 à 11) avant de démarrer `probes`.
pub const START_CAPS_NONE_KEPT: &str = "init: kept 0 start capabilities, closed 10";
/// V2, manifestes de `pong` : `init` ne garde que l'image de démarrage,
/// d'où il recharge `pong`.
pub const START_CAPS_IMAGE_KEPT: &str = "init: kept 1 start capabilities, closed 9";
/// V2 : plus aucun service à relancer, l'image de démarrage est fermée.
pub const START_CAPS_IMAGE_CLOSED: &str = "init: kept 0 start capabilities, closed 1";
pub const PONG_EXITED: &str = "init: pong exited (7), restarting";
/// Ligne d'`init` quand `pong` sort avec le code définitif (3, exigence
/// E7) : jamais relancé, quelle que soit sa politique.
pub const PONG_DEFINITIVE: &str = "init: pong exited (3), not restarted";
/// Ligne du noyau quand le journal est remis à `init` (0.6.21).
pub const DMESG_READABLE: &str = "dmesg: readable by init at index 8 (64 KiB)";
/// Fin de la ligne de la sonde `dmesg-ro` de l'`init` de test (0.6.21) :
/// le journal reçu à l'indice 8, projeté en lecture seule, relu comme le
/// chargeur relit la région préservée, à jour après chaque ligne.
pub const DMESG_RO_LINE: &str = " bytes of kernel log read at index 8, live, writable map refused";
/// Fin de la ligne du noyau pour le tampon GOP posé chez `init` (E4,
/// jalon 1.7) : `framebuffer: <l>x<h>, stride <p>, <rgb|bgr> at index 4`.
pub const FB_LINE: &str = " at index 4";
/// Ligne du noyau sans tampon GOP : `framebuffer: none (<raison>)`.
pub const FB_NONE: &str = "framebuffer: none (";
/// Fin de la ligne de la sonde `framebuffer-rw` de l'`init` de test (E4) :
/// géométrie de `rdx` et `r8` cohérente avec l'indice 4, premier et
/// dernier pixels écrits et relus.
/// Ligne `fast:` (compte mesuré depuis 0.6.12, relecture m3) : au moins
/// 300 bascules directes sur les 400 de 200 allers-retours.
pub const FAST_LINE: Expect = Expect::NumbersIn(&[("fast: ", 300, 400), (" of ", 400, 400)]);
/// Seconde ligne `fast:` (relecture I-1) : autant pendant que la liste de
/// travail révoque les poignées d'un objet détruit, et il lui restait au
/// moins un pas après la série.
pub const FAST_BUSY_LINE: Expect = Expect::NumbersIn(&[
    ("fast: ", 300, 400),
    (" of ", 400, 400),
    (" switches direct while a teardown had ", 1, u64::MAX),
]);
pub const FB_RW_LINE: &str = ", first and last pixels written and read back";

/// Sonde `uaf:` (relecture de 0.6.2 à 0.6.9, C1) : un appel qui déplace
/// la dernière poignée de l'`Endpoint` vers un receveur mourant garde
/// l'enregistrement tenu par l'appelant en attente.
pub const UAF_LINE: &str =
    "uaf: last endpoint handle moved to a dying receiver, record held by the waiting caller";
/// Ligne de `ping` (scénario `services`, 0.11.0) : son bloc de variables
/// locales au fil, préparé par `init` d'après son `PT_TLS`, est juste.
pub const PING_TLS_LINE: &str =
    "ping: thread-local storage: .tdata copied and relocated, .tbss zeroed, fs:0 points to itself";
/// Sonde `lend:` (0.10.2) : la fin d'un prêteur dont la mémoire est tenue
/// par `init` est signalée aussitôt (sortie, panique, quota épuisé) ; la
/// poignée prêtée est refusée (`PeerClosed`), la projection gardée, chaque
/// trame revient.
pub const LEND_LINE: &str = "lend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back";
/// Ligne de l'APIC local en mode x2APIC (QEMU, avec et sans KVM, l'offre)
/// et de sa minuterie.
pub const APIC_X2APIC: &str = "apic: x2apic, timer 100 Hz";
/// Ligne de l'APIC local en mode xAPIC (scénario `no-x2apic`).
pub const APIC_XAPIC: &str = "apic: xapic, timer 100 Hz";
/// Ligne du contrôle des battements : dix battements comptés, en 80 à
/// 150 ms du TSC (le noyau panique sinon).
pub const TIMER_OK: &str = "timer: 10 ticks";
/// Compte des processeurs en service (jalon 1.8), après la minuterie :
/// un seul sans `-smp`, ou quand le code d'entrée n'a pas de page basse.
pub const SMP_ONE: &str = "smp: 1 cpu online";
/// Lignes `smp:` des sondes (0.16.0) : cœurs qui servent des fils (sur un
/// seul : celle-ci), accélération d'un calcul en centièmes (sur un cœur,
/// quelconque ; sur plusieurs, au moins [`SPEEDUP_LEAST`]), course sous un
/// verrou, page de l'horloge entre deux fils, retrait pendant une lecture,
/// mort pendant le calcul.
pub const SMP_SERVE_ONE: &str = "smp: 1 cpus serve threads";
pub const SPEEDUP_ANY: Expect = Expect::NumbersIn(&[(" threads ran a computation ", 0, u64::MAX)]);
/// Accélération exigée sur plusieurs cœurs : 1,3 fois au moins, quel que
/// soit leur nombre. Exigée seulement sous KVM et si l'hôte a au moins
/// autant de cœurs physiques libres que de processeurs simulés
/// ([`with_speedup`], 0.17.1) : un exécuteur de CI partagé, sans KVM, a
/// fait échouer `boot-smp8` en dessous.
pub const SPEEDUP_LEAST: u64 = 130;
pub const SPEEDUP_SMP: Expect =
    Expect::NumbersIn(&[(" threads ran a computation ", SPEEDUP_LEAST, u64::MAX)]);
pub const SMP_RACE_LINE: Expect = Expect::NumbersIn(&[
    ("smp: ", 20, 20),
    (" passes of ", 2, 8),
    (" threads x ", 20_000, 20_000),
]);
pub const SMP_CLOCK_LINE: &str =
    "smp: clock page never backwards over 10000 handoffs between two threads";
pub const SMP_UNMAP_LINE: &str =
    "smp: page unmapped while another thread read it: clean fault at its address, no stale read";
pub const SMP_KILL_LINE: &str = " threads computed ended, killed";

/// Lignes `smp:` des sondes, la première dite par `serve` (cœurs en
/// service), l'accélération attendue par `speedup`.
fn smp_lines(serve: &str, speedup: Expect) -> [Expect; 6] {
    [
        contains(serve),
        speedup,
        SMP_RACE_LINE,
        contains(SMP_CLOCK_LINE),
        contains(SMP_UNMAP_LINE),
        contains(SMP_KILL_LINE),
    ]
}

/// Les lignes `smp:` d'un scénario sur `cpus` processeurs (plus d'un) :
/// celles d'un seul cœur deviennent les siennes ; avec `speedup`, une
/// accélération d'au moins [`SPEEDUP_LEAST`] centièmes est exigée.
/// `BASALTE_TEST_SMP` ne l'exige pas : plusieurs machines de plusieurs
/// processeurs à la fois se partagent les cœurs de l'hôte, et le calcul
/// n'y va pas plus vite (vu : 2 tâches de 4 processeurs sur 4 cœurs).
/// Les scénarios `boot-smp*`, eux, l'exigent, si l'hôte peut la donner
/// ([`with_speedup`]).
fn smp_on(expects: &mut [Expect], cpus: &str, speedup: bool) {
    for e in expects {
        if *e == contains(SMP_SERVE_ONE) {
            *e = Expect::Contains(format!("smp: {cpus} cpus serve threads"));
        } else if speedup && *e == SPEEDUP_ANY {
            *e = SPEEDUP_SMP;
        }
    }
}

/// Processeurs simulés d'un scénario (`-smp`, un seul sans).
pub fn simulated_cpus(scenario: &Scenario) -> usize {
    scenario
        .smp
        .split(',')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(1)
}

/// Vrai si le scénario exige une accélération ([`SPEEDUP_SMP`]).
pub fn demands_speedup(scenario: &Scenario) -> bool {
    scenario.expects.contains(&SPEEDUP_SMP)
}

/// Le scénario tel qu'il sera vérifié sur cet hôte (0.17.1) : sans
/// `required` (pas de KVM, ou moins de cœurs physiques libres que de
/// processeurs simulés, voir `cores::speedup_required`), l'accélération
/// est seulement attendue et affichée, sans seuil ; les lignes qui
/// prouvent la correction (tous les cœurs servent, aucun calcul perdu)
/// restent exigées.
pub fn with_speedup(mut scenario: Scenario, required: bool) -> Scenario {
    if !required {
        for e in &mut scenario.expects {
            if *e == SPEEDUP_SMP {
                *e = SPEEDUP_ANY;
            }
        }
    }
    scenario
}
/// Un processeur annoncé par la MADT qui ne s'est pas présenté : le noyau
/// continue sans lui, les scénarios à plusieurs processeurs l'interdisent.
pub const SMP_NOT_STARTED: &str = "did not start";
/// Pas de page basse pour le code d'entrée des autres processeurs.
pub const SMP_NO_TRAMPOLINE: &str = "smp: no low memory for the trampoline, staying on 1 cpu";
/// Ligne de l'autotest des objets du noyau et des capacités (jalon 1.4),
/// écrite après des appels système faits au nom d'un processus de test,
/// tout détruit et le compte racine revenu à sa valeur de départ.
pub const CAPS_OK: &str = "caps: ok";
/// Ligne de l'autotest de l'anneau 3 (jalon 1.5) : un programme exécuté à
/// l'anneau 3 a passé deux `syscall`, une faute de page sur une page du
/// noyau, une instruction privilégiée et un battement de la minuterie, et
/// le noyau a lu et écrit sa pile par les seules copies permises (une
/// lecture sans `stac` faute sous SMAP).
pub const ENTRY_OK: &str = "entry: ok";
/// Ligne écrite juste avant la première sortie vers `init` (jalon 1.5) :
/// millisecondes depuis l'entrée du noyau.
pub const INIT_ENTERED: &str = "user: init entered at ";
/// Ligne du noyau quand `init` a fini autrement qu'en code 0 (code non
/// nul ou faute).
pub const INIT_EXITED: &str = "kernel: init exited";
/// Ligne du noyau au premier repos sans fil prêt ni échéance : état final
/// sain de l'archive `dist` (scénario `dist-boot`).
pub const KERNEL_IDLE: &str = "kernel: idle, every thread waiting without deadline";
/// Ligne écrite par l'`init` de test par `debug_write` (jalon 1.5) : il
/// tourne à l'anneau 3 dans son espace, et ses appels système sont servis.
pub const INIT_HELLO: &str = "init: started";
/// Dernière ligne de l'`init` de test, avant sa sortie en code 0 (le noyau
/// arrête alors QEMU en succès).
pub const ALL_PASSED: &str = "init: all checks passed";
/// Début de la ligne de la sonde de lecture du noyau ; elle finit par
/// `not present)` en mode isolé, `protection)` sinon
/// ([`kernel_probe_mismatch`]).
pub const KERNEL_PROBE: &str = "fault: probe killed (kernel read at 0xffffffff80000000, ";
/// Ligne du mode des tables du noyau (jalon 1.5) : `cpu: kpti on (pcid)`,
/// `… on (no pcid)`, `… off (rdcl_no)`, `… off (amd)`.
pub const KPTI_LINE: &str = "cpu: kpti ";
/// Ligne du contrôle du cache de PCID (0.4.30) : `pcid: reused slot kept,
/// reload after an inactive unmap flushed, alias seal and unseal flushed
/// the other spaces (<k> kernel, <u> user flushes)` (0.4.37),
/// ou `pcid: off`.
pub const PCID_LINE: &str = "pcid: ";
/// Ligne du contrôle du cache de PCID sans PCID.
pub const PCID_OFF: &str = "pcid: off";
/// Lignes de l'`init` de test sur les fils (tâche 6) : deux fils qui ne
/// cèdent jamais alternent (préemption), `fs:0` suit chaque fil et
/// `thread_set_tls`, aucun fil ne voit les registres de l'autre ;
/// `clock_now(Utc)` (secondes Unix, qui commencent par 1 de 2001 à 2033) ;
/// l'enfant fautif tué, lui seul, lu par `process_status` (0.4.40) ; repos
/// réveillé par la minuterie, sceau d'une grosse mémoire repris et sa mort
/// servie par pas, `need_resched` entre deux bandes, `process_kill` d'un
/// sous-arbre, `process_grant`, mise à mort de soi-même pendant un appel
/// (0.4.44) ; attente par adresse (0.4.50) ; appels du jalon 1.4 servis
/// depuis l'anneau 3 (0.4.51) ; sondes fautives, projection géante,
/// arguments hostiles, fin d'`init` (0.4.52) ; `ping` et `pong` dans deux
/// enfants, quatre poignées transférées (0.5.9) ; mort d'un serveur qui
/// tient un appel devant deux appels en file, `Endpoint` détruites avec des
/// fils en file (0.5.9) ; trois receveurs d'un enfant servent trente
/// appels (0.5.10) ; échéance d'une réception, serveur tué par
/// `process_kill` (`PeerClosed`, cas (a) et (b)) (0.5.11).
fn probe_expectations(full: bool) -> Vec<Expect> {
    let mut lines: Vec<_> = [
    "pcid: page removed while inactive unreadable after reload",
    "fault: faulty child killed alone, dead with vector 14 at its address",
    "sched: alternated 3 times",
    "tls: ok",
    "fpu: ok",
    "clock: utc 1",
    "wait: deadline never early, waiters woken in order, thread ends notified",
    "idle: timer interrupts taken while the core rested",
    "futex: 2 woken by one wake, refusals and deadline checked",
    "lazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces",
    "big: 600-page seal resumed on WouldBlock, its death served in bounded steps",
    // Sur un cœur : « before the caller resumed » ; sur plusieurs (0.16.0) :
    // « on its own core ».
    "resched: a lower band woke init, which ran ",
    "tree: kill took the subtree, granted handles used, a self-kill never resumed",
    "orphan: a computing grandchild killed its parent, its loaded state forgotten at its end",
    "reap: a killed child died while another computed alone",
    "calls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused",
    "ping: sending 1",
    "pong: received 1, replying 2",
    "ping: received 2",
    "transfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved",
    "surface: one page shared by handle, read-only for the receiver, written by one and read live by the other",
    "death: server died holding 1 call (peer closed), 2 queued calls kept",
    "destroy: 2 queued callers closed, 2 queued receivers refused",
    "multi: 3 receivers served 30 calls",
    "notify: interrupt woke server",
    "timeout: ok",
    "peer: closed ok",
    "revoke: 4 handles closed (1 queued), 1 queued call cancelled",
    ].into_iter().map(contains).collect();
    if full {
        lines.extend([FAST_LINE, FAST_BUSY_LINE]);
    } else {
        lines.push(contains(" switches direct while a teardown had "));
    }
    lines.push(contains("window: buffer outside its window refused"));
    if full {
        lines.push(contains(UAF_LINE));
    }
    lines.push(contains(LEND_LINE));
    lines.extend(smp_lines(SMP_SERVE_ONE, SPEEDUP_ANY));
    lines.extend(
        [
            "fault: exact instruction checked, unknown status pages refused",
            "fault: probe killed (page fault at 0x0)",
            "fault: probe killed (stack overflow at 0x",
            KERNEL_PROBE,
            AC_PROBE,
            " MiB mapped, first and last page touched",
            "abi: hostile arguments refused",
        ]
        .into_iter()
        .map(contains),
    );
    if full {
        lines.extend([ACPI_RO_LINE, DMESG_RO_LINE, FB_RW_LINE].map(contains));
    }
    lines.push(contains(ALL_PASSED));
    if !full {
        lines.push(contains(" reloads after an inactive unmap, all flushed"));
    }
    lines.push(contains(" large pages split by seals, "));
    lines
}

/// Sondes de `clac` (0.4.56) : une exception et des interruptions de la
/// minuterie reçues à l'anneau 3 avec `AC` levé ; le noyau de
/// développement panique si un gestionnaire tourne avec `AC`.
pub const AC_PROBE: &str =
    "fault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted";
/// Ligne d'`init` du scénario `nmi-user` sur laquelle l'hôte envoie la NMI.
pub const NMI_WAITING: &str = "nmi: probe spinning with ac set";
/// Ligne du noyau `selftest-nmi` : la NMI est venue de l'anneau 3 pendant
/// la sonde (`AC` levé), son gestionnaire a tourné avec `AC` effacé ; le
/// noyau arrête alors QEMU en succès.
pub const NMI_TAKEN: &str = "nmi: taken in ring 3 with ac set, handler ran with ac clear";
/// Ligne des protections spéculatives (jalon 1.5).
pub const SPEC_LINE: &str = "spec: v2 ";
/// Ligne de l'image de démarrage vérifiée (jalon 1.5).
pub const BOOTIMG_LINE: &str = "bootimg: ";
/// Heure UTC transmise par le chargeur (jalon 1.5) : secondes Unix, qui
/// commencent par 1 de 2001 à 2033.
pub const TIME_LINE: &str = "time: utc 1";
/// Ligne de l'arène DMA (jalon 1.4) : 16 Mio contigus découpés avant
/// l'amorçage de l'allocateur, juste après la ligne des trames.
pub const DMA_LINE: &str = "dma: 16 MiB at 0x";
/// Ligne écrite quand aucune région libre ne contient l'arène : le noyau
/// démarre sans elle (cartes réduites des scénarios `truncate` et
/// `unmapped`).
pub const DMA_NONE: &str = "dma: none, no 16 MiB contiguous region";
/// Préfixe de la ligne écrite quand le noyau ne pose pas de racine des
/// périphériques (carte incomplète, trop de plages exclues).
pub const DEVICES_NONE: &str = "devices: none, ";

/// Ligne du noyau sans unité de remappage DMA (0.18.0).
pub const IOMMU_NONE: &str = "iommu: none, DMA not confined";
/// Ligne du noyau quand la traduction de l'unité de QEMU est en marche.
pub const IOMMU_ON: &str =
    "iommu: 1 unit, translation on (4 levels), common domain: 0 reserved ranges";
/// Ligne du noyau quand l'unité de QEMU remappe aussi les interruptions
/// (0.21.0).
/// Fin d'un domaine de l'IOMMU (0.33.0, audit B3) : quatre tables
/// (quatre niveaux, une page) rendues au compte du pilote.
pub const IOMMU_RELEASED: &str =
    "iommu: domain of 00:03.0 released, 4 tables returned to its account";
pub const IOMMU_REMAPPED: &str = "iommu: interrupts remapped, vectors 33 to 239 only";
/// Un bloc DMA de 1 024 pages pris hors de l'arène (0.19.0, W2), attaché
/// à `edu`, qui écrit dans sa dernière page.
const DMA_BLOCK_COPIED: &str = "edu: 64 bytes copied into the last page of a 1024-page DMA block";
/// Un second bloc refusé par le quota du pilote.
const DMA_BLOCK_REFUSED: &str = "edu: a second 1024-page block refused by its quota";
/// Une surface de 4 pages épinglée par une poignée de lecture seule
/// (0.22.0, K3), puis lâchée ; `edu` relit chacune de ses pages.
const PIN_TAKEN: &str = "edu: a 4-page surface pinned read-only, its own handles closed";
const PIN_READ_BACK: &str = "edu: each pinned page read back by DMA after the surface was let go";
/// Le périphérique `edu` de QEMU, sans masque DMA (28 bits par défaut).
const EDU_DEVICE: &str = "edu,dma_mask=0xffffffffffffffff";
/// L'IOMMU de QEMU (créée avant tout autre périphérique PCI, qui sinon
/// ne passerait pas par elle), puis `edu`.
const IOMMU_DEVICES: &[&str] = &["intel-iommu,intremap=on", EDU_DEVICE];
/// Sa raison quand la carte mémoire est incomplète (`truncate`,
/// `unmapped`).
pub const DEVICES_MAP_INCOMPLETE: &str = "devices: none, memory map incomplete";
/// Ligne de la fréquence du TSC retenue, `tsc: <n> MHz, <origine>`, avec
/// `n` au moins la plus petite fréquence vraisemblable (le noyau panique
/// sinon).
pub const TSC_LINE: Expect = Expect::AtLeast {
    text: "tsc: ",
    min: basalte_tsc::MIN_TSC_HZ / 1_000_000,
};
/// Première ligne chronométrée du scénario `tick-wall`, écrite juste après
/// un battement.
pub const TICK_WALL_START: &str = "tick-wall: start";

/// Seconde ligne chronométrée du scénario `tick-wall`, écrite
/// `WALL_CHECK_TICKS` battements après la première.
pub fn tick_wall_end() -> String {
    format!("tick-wall: {WALL_CHECK_TICKS} ticks")
}

/// Durée de `WALL_CHECK_TICKS` battements à `TICK_HZ` : 2 s.
const TICK_WALL_EXPECTED: Duration = Duration::from_millis(WALL_CHECK_TICKS * 1000 / TICK_HZ);

/// Intervalle, à l'horloge de l'hôte, entre la réception de la première
/// ligne contenant `from` et celle de la première ligne suivante contenant
/// `to`. `stamps` donne, pour chaque ligne reçue, sa place dans `output` et
/// l'instant de sa lecture. `None` si l'une des deux manque.
pub fn wall_interval(
    output: &str,
    stamps: &[(usize, Instant)],
    from: &str,
    to: &str,
) -> Option<Duration> {
    let line_at = |&(at, _): &(usize, Instant)| {
        let rest = output.get(at..)?;
        Some(rest.split_inclusive('\n').next().unwrap_or(rest))
    };
    let start = stamps
        .iter()
        .position(|stamp| line_at(stamp).is_some_and(|l| l.contains(from)))?;
    let end = stamps[start + 1..]
        .iter()
        .find(|stamp| line_at(stamp).is_some_and(|l| l.contains(to)))?;
    Some(end.1.duration_since(stamps[start].1))
}

/// Début de la ligne des coûts mesurés par `quota-exhaust`.
pub const COST_LINE: &str = "cost: object ";

/// Bornes larges des coûts sous KVM (ns : création, recherche,
/// destruction par poignée), dix fois les minimums de cinq tours relevés
/// en 0.4.7 (6, 1 à 2, 3) : une régression d'un ordre de grandeur se
/// voit, la charge d'une suite parallèle non (le noyau garde le minimum
/// de 25 paires de tours étalées sur 250 ms, depuis 0.4.14). Sans KVM (relevé : 71 à 83, 12, 20 à 21), les valeurs
/// sont seulement rapportées : la traduction de TCG les rend sans rapport
/// avec le matériel.
pub const COST_BOUNDS_KVM: [u64; 3] = [60, 20, 30];

/// Contrôle des coûts d'un scénario qui attend la ligne `cost:`, sous KVM
/// seulement.
pub fn check_costs(scenario: &Scenario, output: &str, kvm: bool) -> Result<(), String> {
    if !kvm || !scenario.expects.contains(&contains(COST_LINE)) {
        return Ok(());
    }
    check_bounds(
        output,
        COST_LINE,
        &[
            (COST_LINE, "création", COST_BOUNDS_KVM[0]),
            (" ns, lookup ", "recherche", COST_BOUNDS_KVM[1]),
            (
                " ns, destroy ",
                "destruction par poignée",
                COST_BOUNDS_KVM[2],
            ),
        ],
    )
}

/// Bornes absolues de `bench` sur un hôte virtualisé (ns, exclues) : la
/// cible de la conception, appel nul sous 1 µs, changement de fil sous
/// 2 µs, de processus sous 3 µs. Relevé en 0.4.54 (minimum de dix
/// tranches de 1 000 tours étalées sur 250 ms, cinq lancements par mode) :
/// 93 à 94, 351 à 366, 604 à 633 sans isolement ; 218 à 222, 489 à 500,
/// 757 à 784 isolé. Depuis 0.24.0, une machine physique juge les mesures
/// rapportées au travail de référence ([`BENCH_NOMINALS`]) ; ces bornes ne
/// valent plus que là où les valeurs nominales, relevées sur un autre
/// processeur, ne valent pas.
pub const BENCH_BOUNDS_KVM: [u64; 3] = [1_000, 2_000, 3_000];

/// Bornes absolues d'`ipc-bench` sur un hôte virtualisé (ns, exclues) :
/// aller-retour, coût d'`endpoint_revoke` par poignée ; `bench` sur
/// l'intégration continue (AMD EPYC 9V74, KVM imbriqué) relevait 1 078 à
/// 1 883 ns pour l'aller-retour.
pub const IPC_BENCH_BOUNDS_KVM: [u64; 2] = [5_000, 100];

/// Début de la ligne des mesures de `bench` rapportées au travail de
/// référence (‰, 0.24.0).
pub const BENCH_RELATIVE_LINE: &str = "bench: relative null call ";
/// Début de la ligne des mesures d'`ipc-bench` rapportées au travail de
/// référence (‰, 0.24.0).
pub const IPC_RELATIVE_LINE: &str = "ipc: relative round trip ";
/// Travail du démarrage hors attentes de l'horloge (µs), écrit par un
/// noyau de banc.
pub const BOOT_WORK_LINE: &str = "bench: boot work ";
/// Tour du travail de référence (ns), au mieux de dix tranches.
pub const REFERENCE_LINE: &str = "bench: reference ";

/// Valeurs nominales d'un scénario `bench*` : démarrage, puis appel nul,
/// changements de fil et de processus (‰).
macro_rules! bench_nominal {
    ($boot:expr, $call:expr, $thread:expr, $process:expr) => {
        Nominal {
            boot: $boot,
            line: BENCH_RELATIVE_LINE,
            fields: &[
                (BENCH_RELATIVE_LINE, "appel nul", $call),
                (", thread switch ", "changement de fil", $thread),
                (", process switch ", "changement de processus", $process),
            ],
        }
    };
}

/// Valeurs nominales d'un scénario `ipc-bench*` : démarrage, puis
/// aller-retour et révocation de 1 000 poignées (‰).
macro_rules! ipc_nominal {
    ($boot:expr, $round_trip:expr, $revoke:expr) => {
        Nominal {
            boot: $boot,
            line: IPC_RELATIVE_LINE,
            fields: &[
                (IPC_RELATIVE_LINE, "aller-retour", $round_trip),
                (" handles ", "révocation de 1 000 poignées", $revoke),
            ],
        }
    };
}

/// Valeurs nominales d'un banc sur la machine de développement (0.24.0) :
/// démarrage en tours du travail de référence, puis, pour chaque champ de
/// sa ligne relative, (texte qui le précède, nom, ‰ du tour de référence).
#[derive(Debug, Clone, Copy)]
pub struct Nominal {
    pub boot: u64,
    pub line: &'static str,
    pub fields: &'static [(&'static str, &'static str, u64)],
}

/// Marge des mesures rapportées au travail de référence (%). Relevé
/// (0.24.0, cinq passes des sept bancs) : chaque rapport s'écarte de moins
/// de 3 % de sa valeur nominale, alors que la fréquence de l'hôte varie
/// du simple au double et que les mêmes mesures en ns passaient de 1 720
/// à 4 260 ns d'un lancement à l'autre ; une régression de ×1,5 dépasse
/// la marge de 20 %.
pub const RATIO_MARGIN_PERCENT: u64 = 25;

/// Marge du démarrage (%). Le démarrage touche pour la première fois
/// toute la mémoire de la machine virtuelle : l'hôte y ajoute ses propres
/// fautes de page et sa fréquence du moment, sans rapport avec le noyau.
/// Rapporté au meilleur tour de référence, le temps ne peut qu'en être
/// allongé. Relevé (0.24.0, 41 lancements) : 36 à moins de 3 % de la
/// valeur nominale, les autres à +12, +28, +32 et deux fois +34 %. Un
/// lancement au-delà de la marge est relancé ([`BENCH_ATTEMPTS`]) ; ×1,5
/// la dépasse de 15 %.
pub const BOOT_MARGIN_PERCENT: u64 = 30;

/// Valeurs nominales des bancs, relevées sur la machine de développement
/// (0.24.0, médiane de cinq passes). Un autre processeur physique peut
/// les démentir : `cargo xtask test bench` écrit les lignes relatives, à
/// reporter ici. Démarrage relevé de nouveau en 0.32.0 (médiane de cinq
/// passes de chaque banc, seul) : de 15 à 20 % plus court qu'en 0.24.0 ;
/// avec les anciennes valeurs, la régression injectée (×1,5) ne dépassait
/// plus la marge que de peu, et une fois sur deux plus du tout sous la
/// charge de la porte.
pub const BENCH_NOMINALS: &[(&str, Nominal)] = &[
    ("bench", bench_nominal!(92_800, 630, 2_296, 4_321)),
    ("bench-kpti", bench_nominal!(97_800, 1_018, 2_699, 5_027)),
    ("bench-flat", bench_nominal!(97_600, 622, 2_302, 4_436)),
    ("bench-trace", bench_nominal!(100_400, 991, 2_294, 4_464)),
    (
        "bench-trace-kpti",
        bench_nominal!(95_300, 1_402, 2_738, 5_215),
    ),
    ("ipc-bench", ipc_nominal!(98_000, 7_995, 24_444)),
    ("ipc-bench-kpti", ipc_nominal!(89_600, 9_199, 31_123)),
];

/// Scénario dont le noyau injecte une régression de ×1,5 (fonctionnalité
/// `bench-regression`) : il réussit si les bornes de `bench` la refusent.
pub const REGRESSION_SCENARIO: &str = "bench-regression";

/// Valeurs nominales du scénario `name` (celles de `bench` pour
/// [`REGRESSION_SCENARIO`]).
pub fn nominal_of(name: &str) -> Option<Nominal> {
    let name = if name == REGRESSION_SCENARIO {
        "bench"
    } else {
        name
    };
    BENCH_NOMINALS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|&(_, nominal)| nominal)
}

/// `value` au-delà de `nominal` augmenté de `margin` % ?
fn beyond(value: u64, nominal: u64, margin: u64) -> Option<u64> {
    let bound = nominal * (100 + margin) / 100;
    (value > bound).then_some(bound)
}

/// Dépassements des valeurs nominales de `nominal` dans `output` :
/// démarrage, puis chaque champ de la ligne relative. Erreur : une ligne
/// absente ou illisible.
fn relative_misses(output: &str, nominal: &Nominal) -> Result<Vec<String>, String> {
    let line = |marker: &str| {
        output
            .lines()
            .find(|l| l.contains(marker))
            .ok_or_else(|| format!("ligne « {marker} » absente"))
    };
    let value = |marker: &str, text: &str| {
        let l = line(marker)?;
        number_after(l, text).ok_or_else(|| format!("mesure illisible : « {l} »"))
    };
    let mut misses = Vec::new();
    let us = value(BOOT_WORK_LINE, BOOT_WORK_LINE)?;
    let reference = value(REFERENCE_LINE, REFERENCE_LINE)?.max(1);
    let rounds = us * 1000 / reference;
    if let Some(bound) = beyond(rounds, nominal.boot, BOOT_MARGIN_PERCENT) {
        misses.push(format!(
            "démarrage : {rounds} tours de référence ({us} µs hors attentes de l'horloge, tour de {reference} ns), au-delà de {bound} (nominal {}, marge de {BOOT_MARGIN_PERCENT} %)",
            nominal.boot
        ));
    }
    for &(text, what, n) in nominal.fields {
        let v = value(nominal.line, text)?;
        if let Some(bound) = beyond(v, n, RATIO_MARGIN_PERCENT) {
            misses.push(format!(
                "{what} : {v} ‰ de la référence, au-delà de {bound} (nominal {n}, marge de {RATIO_MARGIN_PERCENT} %)"
            ));
        }
    }
    Ok(misses)
}

/// Début du message d'un dépassement d'une valeur nominale.
const BENCH_MISS: &str = "banc : ";

/// Verdict des mesures relatives du banc `scenario` sur une machine
/// physique sous KVM : aucun dépassement ; pour [`REGRESSION_SCENARIO`],
/// au contraire, le démarrage et le changement de processus refusés.
fn check_relative(scenario: &Scenario, output: &str) -> Result<(), String> {
    let nominal = nominal_of(scenario.name)
        .ok_or_else(|| format!("{}: aucune valeur nominale", scenario.name))?;
    let misses = relative_misses(output, &nominal)?;
    if scenario.name == REGRESSION_SCENARIO {
        let seen = |what: &str| misses.iter().any(|m| m.starts_with(what));
        return if seen("démarrage") && seen("changement de processus") {
            Ok(())
        } else {
            Err(format!(
                "régression injectée (×1,5) non refusée : {}",
                if misses.is_empty() {
                    "aucun dépassement".to_string()
                } else {
                    misses.join(" ; ")
                }
            ))
        };
    }
    if misses.is_empty() {
        Ok(())
    } else {
        Err(format!("{BENCH_MISS}{}", misses.join(" ; ")))
    }
}

/// Contrôle des mesures d'un scénario qui attend la ligne `bench:`, sous
/// KVM seulement : sur une machine physique, les valeurs nominales
/// rapportées au travail de référence ; sur un hôte virtualisé, les
/// bornes absolues [`BENCH_BOUNDS_KVM`] (démarrage non vérifié).
pub fn check_bench(
    scenario: &Scenario,
    output: &str,
    kvm: bool,
    nested: bool,
) -> Result<(), String> {
    if !kvm || !scenario.expects.contains(&BENCH_LINE) {
        return Ok(());
    }
    if !nested {
        return check_relative(scenario, output);
    }
    // La régression injectée n'a de sens que rapportée aux valeurs
    // nominales.
    if scenario.name == REGRESSION_SCENARIO {
        return Ok(());
    }
    let [call, thread, process] = BENCH_BOUNDS_KVM.map(|b| b - 1);
    check_bounds(
        output,
        "bench: null call ",
        &[
            ("bench: null call ", "appel nul", call),
            (" ns, thread switch ", "changement de fil", thread),
            (" ns, process switch ", "changement de processus", process),
        ],
    )
}

/// Contrôle des mesures d'un scénario qui attend la ligne `ipc: round
/// trip`, sous KVM seulement, comme [`check_bench`] (bornes absolues
/// [`IPC_BENCH_BOUNDS_KVM`] sur un hôte virtualisé).
pub fn check_ipc_bench(
    scenario: &Scenario,
    output: &str,
    kvm: bool,
    nested: bool,
) -> Result<(), String> {
    if !kvm || !scenario.expects.contains(&IPC_ROUND_TRIP_LINE) {
        return Ok(());
    }
    if !nested {
        return check_relative(scenario, output);
    }
    let [round_trip, revoke] = IPC_BENCH_BOUNDS_KVM.map(|b| b - 1);
    check_bounds(
        output,
        "ipc: round trip ",
        &[("ipc: round trip ", "aller-retour (ipc-bench)", round_trip)],
    )?;
    check_bounds(
        output,
        "ipc: revoke ",
        &[("ipc: revoke ", "révocation par poignée", revoke)],
    )
}

/// Vrai si l'hôte est lui-même une machine virtuelle : une ligne `flags`
/// de son `/proc/cpuinfo` porte le drapeau `hypervisor` (0.6.24). KVM y
/// est alors imbriqué : chaque sortie de la machine virtuelle, et la
/// première écriture de chaque page du tampon d'écran, y coûtent bien
/// plus que sur une machine physique (dessin de l'écran : 2 ms sur la
/// machine de développement, 9 à 37 ms sur l'exécuteur de l'intégration
/// continue). Le démarrage n'y est pas vérifié, et les valeurs nominales
/// des bancs, relevées sur un autre processeur, n'y valent pas : les
/// bornes absolues, étalonnées sur cet exécuteur, s'y appliquent.
pub fn host_is_virtual(cpuinfo: &str) -> bool {
    cpuinfo
        .lines()
        .filter(|line| line.starts_with("flags"))
        .any(|line| line.split_whitespace().any(|flag| flag == "hypervisor"))
}

/// Ligne affichée sur un hôte virtualisé.
pub const NESTED_NOTE: &str =
    "hôte virtualisé (KVM imbriqué) : démarrage non vérifié, bancs jugés sur leurs bornes absolues";

/// Lancements au plus d'un banc dont **seules** des valeurs nominales ont
/// été dépassées (0.6.22 pour le démarrage, 0.24.0 pour toutes). Un hôte
/// chargé retire le processeur ou baisse sa fréquence au milieu d'une
/// mesure, sans que le noyau y soit pour rien ; une vraie régression, elle,
/// dépasse à chaque lancement. Chaque dépassement est affiché ; tout autre
/// échec n'est jamais relancé. Relevé (0.24.0) : un lancement sur trois
/// au plus dépasse la marge du démarrage quand l'hôte est occupé ; huit
/// lancements de suite, moins d'une fois sur 6 000.
pub const BENCH_ATTEMPTS: u32 = 8;

/// Vrai si `reason` est un dépassement de valeurs nominales, rien
/// d'autre.
pub fn is_bench_miss(reason: &str) -> bool {
    reason.starts_with(BENCH_MISS)
}

/// Lance `run` jusqu'à [`BENCH_ATTEMPTS`] fois tant que son échec est un
/// dépassement de valeurs nominales. Réussite : ses mesures, suivies d'une
/// ligne par dépassement précédent. Échec : le dernier, avec les
/// dépassements précédents.
pub fn best_bench_of(
    mut run: impl FnMut() -> Result<Vec<String>, String>,
) -> Result<Vec<String>, String> {
    let mut misses: Vec<String> = Vec::new();
    loop {
        match run() {
            Ok(mut measures) => {
                for (i, miss) in misses.iter().enumerate() {
                    measures.push(format!("lancement {} écarté, {miss}", i + 1));
                }
                return Ok(measures);
            }
            Err(reason) if is_bench_miss(&reason) && (misses.len() as u32) < BENCH_ATTEMPTS - 1 => {
                let first_line = reason.lines().next().unwrap_or_default();
                misses.push(first_line.to_string());
            }
            Err(reason) if misses.is_empty() => return Err(reason),
            Err(reason) => {
                return Err(format!(
                    "{reason}\n(après {} lancement(s) écarté(s) : {})",
                    misses.len(),
                    misses.join(" ; ")
                ));
            }
        }
    }
}

/// Contrôle de la première ligne de `output` contenant `marker` : chaque
/// champ `(texte, nom, borne)` est le nombre qui suit `texte`, au plus
/// `borne` ns.
fn check_bounds(output: &str, marker: &str, fields: &[(&str, &str, u64)]) -> Result<(), String> {
    let line = output
        .lines()
        .find(|l| l.contains(marker))
        .ok_or_else(|| format!("ligne « {marker} » absente"))?;
    for &(text, what, bound) in fields {
        match number_after(line, text) {
            Some(v) if v <= bound => {}
            Some(v) => {
                return Err(format!(
                    "coût de {what} : {v} ns, au-delà de {bound} ns sous KVM"
                ));
            }
            None => return Err(format!("coût de {what} illisible : « {line} »")),
        }
    }
    Ok(())
}

/// Contrôle de l'intervalle chronométré du scénario (`Scenario::wall`),
/// s'il en a un.
pub fn check_wall(
    scenario: &Scenario,
    output: &str,
    stamps: &[(usize, Instant)],
) -> Result<(), String> {
    let Some(wall) = &scenario.wall else {
        return Ok(());
    };
    let interval = wall_interval(output, stamps, wall.from, &wall.to)
        .ok_or_else(|| format!("intervalle « {} » → « {} » introuvable", wall.from, wall.to))?;
    if interval < wall.min || interval > wall.max {
        return Err(format!(
            "« {} » → « {} » : {} ms à l'horloge de l'hôte (attendu {} à {} ms)",
            wall.from,
            wall.to,
            interval.as_millis(),
            wall.min.as_millis(),
            wall.max.as_millis()
        ));
    }
    Ok(())
}

/// Trames libres au moins dans le scénario `boot` : les 128 Mio de son
/// minimum de mémoire utilisable, moins 1 % pour les métadonnées de
/// l'allocateur (12 octets par trame de 4 Kio, 0,3 %).
pub const MIN_BOOT_FRAMES: u64 = 128 * 1024 * 1024 / basalte_arch::PAGE_SIZE * 99 / 100;

/// Blocs de 1 Mio au moins que le tas du noyau (16 Mio, `KERNEL_HEAP_MAX`)
/// accorde avant de refuser, dans le scénario `heap-guard` : tous sauf un,
/// les premières pages de la région tenant les blocs des classes.
pub const HEAP_GUARD_MIN_MIB: u64 = 15;

/// Trames de 4 Kio dans `mib` Mio : le plus de trames que l'allocateur
/// d'une machine virtuelle de cette taille puisse compter.
pub const fn frames_of(mib: u32) -> u64 {
    mib as u64 * 1024 * 1024 / basalte_arch::PAGE_SIZE
}

/// Mémoire du scénario `big-memory`, en Mio : 8 Gio, 32 fois celle des
/// autres scénarios. Avec KVM, QEMU n'alloue la mémoire de l'invité qu'à
/// la première écriture.
pub const BIG_MEMORY_MIB: u32 = 8192;

/// Mémoire utilisable au moins dans `big-memory` : 8 Gio moins 256 Mio
/// (relevé : 8185 Mio ; le micrologiciel en garde quelques Mio).
pub const BIG_MEMORY_MIN_USABLE_MIB: u32 = BIG_MEMORY_MIB - 256;

/// Trames libres au moins dans `big-memory` : celles de sa mémoire
/// utilisable minimale, moins 1 % pour les métadonnées de l'allocateur
/// (relevé : 2 087 673).
pub const BIG_MEMORY_MIN_FRAMES: u64 = frames_of(BIG_MEMORY_MIN_USABLE_MIB) * 99 / 100;

/// Trames libres au moins dans un scénario à mémoire réduite (`truncate`,
/// `unmapped`, au moins 1 Mio utilisable) : de quoi amorcer le tas.
pub const MIN_FRAMES: u64 = 64;

/// Pages au moins débitées au processus de `quota-exhaust` à son refus :
/// les trames libres minimales de `boot`, moins l'arène DMA (4 096 trames)
/// et 1 024 pour la réserve du noyau, les métadonnées et les tables.
pub const QUOTA_MIN_PAGES: u64 = MIN_BOOT_FRAMES - 4096 - 1024;

/// Réserve du noyau au moins dans `quota-exhaust`, calculée ici sans le
/// noyau : une page par tranche de 2 Mio des trames libres minimales de
/// `boot`, 16 pages, 18 pour le seul processeur de QEMU. Une réserve mise
/// à 0 (ou une formule réduite) dans le noyau échoue ici.
pub const QUOTA_MIN_RESERVE: u64 = MIN_BOOT_FRAMES.div_ceil(512) + 16 + 18;

/// Ligne de la réserve du noyau, restée intacte à l'épuisement du quota
/// (le noyau panique s'il en manque une seule trame).
pub const QUOTA_RESERVE_LINE: Expect = Expect::AtLeastEnding {
    text: "quota: kernel reserve ",
    min: QUOTA_MIN_RESERVE,
    end: " frames kept",
};

/// Ligne du scénario `quota-exhaust`, écrite après le retour de tout.
pub const QUOTA_LINE: Expect = Expect::AtLeastEnding {
    text: "quota: exhausted at ",
    min: QUOTA_MIN_PAGES,
    end: " pages, frames intact",
};

/// Scénario d'une exception volontaire : la fonctionnalité `features` la
/// déclenche après l'autotest des trappes ; `fault` décrit la ligne
/// d'annonce et la panique attendues. Arrêt en échec, sans survie ni
/// `init: all checks passed`.
/// Scénario d'un accès du noyau qu'une protection du processeur ou des
/// tables refuse : la ligne `announce` puis une faute de page décrite par
/// `fault` ; `escaped` (l'accès a réussi) est interdit.
fn supervisor_fault_scenario(
    name: &'static str,
    purpose: &'static str,
    features: &'static [&'static str],
    announce: &'static str,
    fault: &'static str,
    escaped: &'static str,
) -> Scenario {
    let mut s = fault_scenario(
        name,
        purpose,
        features,
        // La description n'apparaît que sur la ligne `panic: page fault at
        // rip …` (attentes lues ligne à ligne, dans l'ordre).
        vec![
            contains(announce),
            Expect::AllOf(vec![
                "panic: page fault at rip ".to_string(),
                fault.to_string(),
            ]),
        ],
    );
    s.forbids.push(escaped);
    s
}

/// Ligne du service sans la capacité d'arrêt.
pub const POWER_BYSTANDER: &str =
    "bystander: 128 requests refused without the capability, still running";
/// Ligne du même service, qui ne tient que son journal : la mémoire de la
/// machine lue par `system_info` (0.8.0), dans les bornes du scénario
/// `boot` — au plus la mémoire de la machine virtuelle.
pub const POWER_BYSTANDER_MEMORY: Expect = Expect::NumbersIn(&[
    ("bystander: memory ", 128, MEMORY_MIB as u64),
    (" MiB usable of ", 128, MEMORY_MIB as u64),
]);
/// Ligne du noyau quand l'arrêt écrit n'a pas éteint la machine.
pub const POWER_STUCK: &str = "power: the machine did not power off";
/// Code de sortie de QEMU quand la machine s'éteint (état S5).
pub const EXIT_POWER_OFF: i32 = 0;

/// Arrêt ou redémarrage demandé par un service, sur le noyau de `dist` :
/// attentes dans l'ordre, puis le code de sortie de QEMU.
fn power_scenario(
    name: &'static str,
    purpose: &'static str,
    kernel_features: &'static [&'static str],
    kernel_image: KernelImage,
    steps: &[&str],
    forbids: &[&'static str],
    exit_code: i32,
) -> Scenario {
    // Le service sans capacité dit la mémoire juste avant sa ligne.
    let mut expects = Vec::new();
    for step in steps {
        if *step == POWER_BYSTANDER {
            expects.push(POWER_BYSTANDER_MEMORY);
        }
        expects.push(contains(step));
    }
    let mut all_forbids = vec!["panic:", "FAILED", "init: check", INIT_EXITED];
    all_forbids.extend(forbids);
    Scenario {
        kernel_features,
        kernel_image,
        expects,
        exit_code: Some(exit_code),
        forbids: all_forbids,
        ..driver_scenario(name, purpose, kernel_image, &[])
    }
}

/// Ligne du noyau, juste après la bannière : sa variante. `shipped` : les
/// appels de développement (`debug_write`, `debug_exit`…) n'y sont pas
/// compilés ; `development` : ils y sont. La même condition de
/// compilation que la table des appels.
pub const KERNEL_SHIPPED: &str = "kernel: shipped (no development system calls)";
pub const KERNEL_DEVELOPMENT: &str = "kernel: development (debug system calls present)";

/// Ligne du service sans la capacité `smbios`.
pub const SMBIOS_BYSTANDER: &str = "bystander: no memory handle without the capability";
/// Ligne du service qui déclare `smbios` quand rien ne lui est remis.
pub const SMBIOS_NOT_HANDED: &str = "smbios-probe: no SMBIOS copy handed";

/// Sonde de la copie des tables SMBIOS sur un noyau livré : lignes du
/// noyau (avant `init`), puis lignes des deux services — indépendants,
/// donc dans un ordre quelconque ([`Expect::AnyOrder`]) —, puis la fin
/// d'`init`.
fn smbios_scenario(
    name: &'static str,
    purpose: &'static str,
    kernel_features: &'static [&'static str],
    kernel: &[Expect],
    services: &[Expect],
    forbids: &[&'static str],
) -> Scenario {
    let mut s = driver_scenario(name, purpose, KernelImage::SmbiosProbe, &[]);
    let mut expects = kernel.to_vec();
    expects.push(contains(INIT_ENTERED));
    expects.extend(services.iter().cloned());
    expects.push(contains(ALL_PASSED));
    s.kernel_features = kernel_features;
    s.expects = expects;
    s.forbids.extend(forbids);
    s
}

/// Sonde lancée seule par `init`. Les deux essais du clavier passent
/// par le moniteur de QEMU, après que le service a lié sa notification.
/// `s`, avec la ligne `line` du noyau attendue avant l'entrée d'`init`
/// (les autres attentes sont lues dans l'ordre).
fn kernel_line_first(line: &'static str, mut s: Scenario) -> Scenario {
    s.expects.insert(0, contains(line));
    s
}

fn driver_scenario(
    name: &'static str,
    purpose: &'static str,
    kernel_image: KernelImage,
    steps: &[&str],
) -> Scenario {
    let mut expects = vec![contains(INIT_ENTERED)];
    expects.extend(steps.iter().map(|s| contains(s)));
    expects.push(contains(ALL_PASSED));
    Scenario {
        name,
        purpose,
        kernel_features: &[],
        boot_features: &[],
        kernel_image,
        expects,
        exit_code: Some(EXIT_SUCCESS),
        forbids_before_input: &[],
        forbids: vec!["panic:", "FAILED", "init: check"],
        input: vec![],
        max_count: &[],
        memory_mib: MEMORY_MIB,
        cpu_flags: &[],
        smp: "",
        machine: "",
        devices: &[],
        slow: false,
        serial: false,
        timeout: None,
        screen: None,
        wall: None,
    }
}

/// Scénario de l'échéance d'un appel (0.30.0) sur `cpus` processeurs.
fn stats_scenario(name: &'static str, cpus: &'static str) -> Scenario {
    on_cpus(
        driver_scenario(
            name,
            "statistiques du système (0.32.0, demande du moniteur système de Jaspe) : un service qui déclare stats tient l'objet des statistiques avec READ seul et lit par stats_read une page par cœur (version, battements au repos, dans un processus, dans le noyau, qui ne font que croître, ceux des processus pendant qu'il calcule), la page de la mémoire (total, libres, débitées, processus) et la liste des processus par pages de trois, curseur tenu par son fil (chaque processus une fois, identifiants croissants, init et les services nommés, son compte, ses poignées, son temps) ; page, cœur et argument inconnus refusés ; un service sans stats ne les lit par aucune poignée",
            KernelImage::Stats,
            &[
                "stats-blind: no handle reads the statistics",
                "stats-probe: READ only, unknown pages and arguments refused",
                "stats-probe: one page per core, ticks only grow, process ticks while computing",
                "stats-probe: memory page: total, free, debited, processes",
                "stats-probe: kernel page: free, processes and kernel add up, touched pages held",
                "stats-probe: process list by pages of three, every process once, names, accounts, handles, time",
            ],
        ),
        cpus,
    )
}

fn call_deadline_scenario(name: &'static str, cpus: &'static str) -> Scenario {
    on_cpus(
        driver_scenario(
            name,
            "appel à échéance (0.30.0, audit de l'assemblage) : un client appelle un serveur lent par basalte_sys::call_until ; servi à temps, il a sa réponse et aucune échéance ne tombe ensuite ; gardé par le serveur, il sort à l'échéance avec TimedOut, pas avant ; resté en file pendant que le serveur ne reçoit plus, il sort de même et n'est jamais livré ; la réponse tardive du serveur est refusée (BadState) et il continue de servir ; il connaît d'avance l'étiquette de son client par peer:deadline-client (0.37.0)",
            KernelImage::CallDeadline,
            &[
                "deadline-server: its client known by name, calls tagged with that index",
                "deadline-client: answered before its deadline, nothing fell after",
                "deadline-client: timed out awaiting its reply after ",
                "deadline-client: timed out in the queue (deadline 50 ms)",
                "deadline-server: late reply refused (BadState), still serving",
                "deadline-client: server still serving, never received the expired call",
            ],
        ),
        cpus,
    )
}

/// Scénario des échéances (0.39.0) sur `cpus` processeurs, seul : un autre
/// scénario en même temps mesurerait l'hôte. La sonde exige les échéances
/// fines si la machine les permet ; `fallback` : elle doit s'en tenir au
/// battement, pour la raison donnée par le noyau.
fn deadline_scenario(
    name: &'static str,
    purpose: &'static str,
    cpus: &'static str,
    fallback: Option<&'static str>,
) -> Scenario {
    let mut s = driver_scenario(
        name,
        purpose,
        KernelImage::DeadlineLag,
        &[
            "deadline-lag: idle: ",
            "deadline-lag: idle far: 60 deadlines, late by ",
            "deadline-lag: busy: ",
            "deadline-lag: busy far: 60 deadlines, late by ",
            "deadline-lag: 32 threads took ",
            " urgent threads took ",
            "deadline-lag: lost 0 of ",
            "deadline-lag: every cpu still ticks",
            // « every … kept » ou « <n> … passed » : [`time_limits`] en juge.
            " time limit",
            "deadline-lag: none served early",
        ],
    );
    match fallback {
        Some(reason) => s.expects.insert(0, contains(reason)),
        None => s.forbids.push("on a machine that allows more"),
    }
    on_cpus(Scenario { serial: true, ..s }, cpus)
}

/// Bornes de temps de la sonde des échéances : dépassées, elles font échouer,
/// sauf sur un hôte lui-même virtuel, dont le propre hôte peut retenir les
/// processeurs ; la ligne à afficher alors. Les pertes, elles, font échouer
/// partout.
pub fn time_limits(output: &str, host_is_virtual: bool) -> Result<Option<String>, String> {
    let passed = output
        .lines()
        .find(|line| line.starts_with("deadline-lag: ") && line.ends_with(" time limits passed"));
    match passed {
        None => Ok(None),
        Some(_) if host_is_virtual => Ok(Some(
            "bornes de temps dépassées, non jugées : l'hôte est lui-même virtuel".to_string(),
        )),
        Some(line) => Err(format!("borne de temps dépassée : {line}")),
    }
}

/// Vrai si le scénario n'éprouve rien sans échéances fines : il abîme ou
/// retarde la minuterie « une fois ».
pub fn needs_fine_deadlines(scenario: &Scenario) -> bool {
    (scenario.kernel_features.iter())
        .any(|f| ["selftest-held-arming", "selftest-timer-faults"].contains(f))
}

/// Pourquoi les échéances fines ne peuvent pas exister ici ; `None` si elles
/// le peuvent. `warnings` : ce que QEMU dit de `-cpu host,+invtsc,+arat` ; il
/// nomme chaque propriété que l'hôte n'offre pas.
pub fn no_fine_deadlines(kvm: bool, warnings: &str) -> Option<&'static str> {
    let refused = |name: &str| {
        warnings
            .lines()
            .any(|l| l.contains("doesn't support requested feature") && l.contains(name))
    };
    if !kvm {
        Some("sans KVM, pas de TSC invariant, donc pas d'échéances fines à éprouver")
    } else if refused(".invtsc") {
        Some("l'hôte n'offre pas de TSC invariant, donc pas d'échéances fines à éprouver")
    } else if refused(".arat") {
        Some("l'hôte n'offre pas ARAT, donc pas d'échéances fines à éprouver")
    } else {
        None
    }
}

/// Cœur retenu pendant qu'il s'arme : échoue si le noyau n'a pas dit l'avoir
/// été aux deux endroits. Sauté là où les échéances fines ne peuvent pas
/// exister ([`needs_fine_deadlines`]).
fn deadline_held_scenario() -> Scenario {
    let mut s = deadline_scenario(
        "deadline-held",
        "cœur retenu pendant qu'il arme sa minuterie (0.39.0 ; noyau de test) : toutes les 100 ms, 3 ms d'attente active entre l'heure et l'armement, puis entre la lecture du TSC et l'écriture du décompte, comme un hôte qui le suspend ; aucune échéance perdue ni en avance ; échoue s'il n'a pas été retenu ; sauté sans KVM ou sans TSC invariant",
        "4",
        None,
    );
    // Pendant la première série (plus de 2 s), dans cet ordre : l'écriture
    // du décompte commence avec les battements.
    let idle = contains("deadline-lag: idle: ");
    let first = s.expects.iter().position(|e| *e == idle);
    let first = first.expect("la première série est attendue");
    for place in ["before arming", "before its count was written"] {
        let held = format!("timer: core held 10 times {place}");
        s.expects.insert(first, contains(&held));
    }
    Scenario {
        kernel_features: &["selftest-held-arming"],
        ..s
    }
}

/// Minuteries en défaut : chaque panne doit être dite, sinon rien n'est
/// éprouvé.
fn timer_faults_scenario() -> Scenario {
    let mut s = deadline_scenario(
        "timer-faults",
        "minuterie en défaut (0.39.0, relecture ; noyau de test) : celle du cœur 1 est muette à son essai de démarrage, il garde la minuterie périodique et le noyau le dit ; celle du cœur 2 se perd une fois en service, un autre cœur la relance ; le cœur 3 reste sourd une demi-seconde, et le journal le dit après dix relances ; tous battent encore à la fin, aucune échéance n'est perdue ni en avance ; sauté sans KVM ou sans TSC invariant",
        "4",
        Some("timer: fine deadlines: no on 1 of 4 cpus"),
    );
    // Pendant les séries, sans ordre promis avec les lignes de la sonde.
    let mut lines = std::mem::take(&mut s.expects);
    let settled = contains("deadline-lag: lost 0 of ");
    let settled = lines.iter().position(|e| *e == settled);
    let rest = lines.split_off(settled.expect("le compte des pertes est attendu"));
    lines.push(contains("timer: cpu 2 loses its timer once"));
    lines.push(contains("timer: cpu 3 silent after 10 wake-ups"));
    s.expects = vec![Expect::AnyOrder(lines)];
    s.expects.extend(rest);
    Scenario {
        kernel_features: &["selftest-timer-faults"],
        ..s
    }
}

/// Ligne affichée sous un scénario réussi où les échéances fines n'ont pas
/// été essayées, la machine ne les permettant pas ; `None` sinon.
pub fn coarse_note(output: &str) -> Option<String> {
    output
        .contains("deadline-lag: served by the tick, as this machine requires")
        .then(|| "échéances fines non essayées : la machine ne les permet pas".to_string())
}

/// Retard des échéances ([`deadline_scenario`]).
fn deadline_lag_scenario(name: &'static str, cpus: &'static str) -> Scenario {
    deadline_scenario(
        name,
        "retard des échéances (0.39.0, demande de l'assemblage) : 1 000 échéances de 5 µs à 5 ms et 60 de 11 à 60 ms par wait, futex_wait et un appel que personne ne reçoit, au repos puis tous les cœurs pris par un calcul moins prioritaire ; aucune servie en avance ni perdue, retard médian d'au plus 100 µs et neuf sur dix d'au plus 1 ms (jusqu'en 0.38.1, elles attendaient le battement de 10 ms) ; des fils qui ne font que des pauses de 1 µs, dans la bande d'un calcul puis plus urgents que lui, le laissent avancer, sans plus d'une interruption d'échéance par 50 µs et par cœur ; sur une machine sans ARAT ou sans TSC invariant (QEMU sans KVM), les échéances suivent le battement",
        cpus,
        None,
    )
}

/// Scénario de l'image partagée (0.17.0) sur `smp` processeurs (vide :
/// celui de la suite) ; 512 Mio : l'image porte 64 Mio de données, que
/// `sharer` copie aussi pour la mesure.
fn shared_image_scenario(name: &'static str, purpose: &'static str, smp: &'static str) -> Scenario {
    let mut s = driver_scenario(
        name,
        purpose,
        KernelImage::SharedImage,
        &[
            "sharer: boot-image+give gives READ, MAP, EXECUTE, DUPLICATE, TRANSFER; WRITE never derived",
            "sharer: 64 MiB copied in ",
            "sharer: 64 MiB projected without copy, faster than the copy",
            "shared: 64 MiB read through the window, only tables debited, never writable",
            "sharer: two children read the same 64 MiB through one window, as generated",
            "sharer: a write to the shared window faults (present page, write, user)",
            "sharer: a write to the shared text faults (present page, write, user)",
            "sharer: a child debits ",
            "sharer: quota back after its children",
        ],
    );
    s.memory_mib = 512;
    s.smp = smp;
    s
}

/// Ce que dit la sonde quand la broche n'a rien laissé passer avant
/// l'acquittement (ligne de niveau).
/// Écrit par la panique sur plusieurs cœurs, tous les autres arrêtés.
pub const SMP_OTHERS_STOPPED: &str = "smp: 3 of 3 other cpus stopped";

pub const IRQ_LINE_MASKED: &str = "irq-line: masked until ack, ready again";
/// Ce qu'elle dit quand un front est passé et a été retenu par la porte
/// (ligne sur front).
pub const IRQ_LINE_HELD: &str = "irq-line: held until ack, signalled once, ready again";
/// Une touche arrive quand personne ne tient la ligne, puis la sonde se
/// lie : ce qu'elle dit avant, et les deux issues.
pub const IRQ_LINE_UNBOUND: &str = "irq-line: unbound, a key is expected";
pub const IRQ_LINE_LATE_SIGNALLED: &str = "irq-line: raised before bind, signalled at bind";
pub const IRQ_LINE_LATE_SILENT: &str = "irq-line: raised before bind, silent until drained";
pub const IRQ_LINE_DRAINED: &str = "irq-line: drained, waiting for the next key";

/// Les deux scénarios de la ligne du clavier : même sonde, même image,
/// seul le noyau diffère ; chacun exige sa ligne et interdit l'autre.
/// La même machine avec l'IOMMU de QEMU, interruptions remappées
/// (0.21.0) : la ligne du noyau qui le dit vient d'abord.
fn remapped(scenario: Scenario) -> Scenario {
    kernel_line_first(
        IOMMU_REMAPPED,
        Scenario {
            devices: &["intel-iommu,intremap=on"],
            machine: "kernel-irqchip=split",
            ..scenario
        },
    )
}

fn irq_line_scenario(
    name: &'static str,
    purpose: &'static str,
    kernel_features: &'static [&'static str],
    said: &'static str,
    unsaid: &'static str,
    late: &'static str,
    smp: &'static str,
) -> Scenario {
    let mut scenario = Scenario {
        kernel_features,
        smp,
        machine: "",
        input: vec![
            Input::on("irq-line: ready", "\x01csendkey a 150\r\x01c"),
            Input::on(said, "\x01csendkey b 150\r\x01c"),
            Input::on(IRQ_LINE_UNBOUND, "\x01csendkey c 150\r\x01c"),
            Input::on(IRQ_LINE_DRAINED, "\x01csendkey d 150\r\x01c"),
        ],
        forbids_before_input: &[("irq-line: ready again", 0), ("irq-line: IRQ 1 and 12", 1)],
        ..driver_scenario(
            name,
            purpose,
            KernelImage::IrqLine,
            &[
                START_CAPS_NONE_KEPT,
                "irq-line: ready",
                said,
                IRQ_LINE_UNBOUND,
                late,
                IRQ_LINE_DRAINED,
                "irq-line: IRQ 1 and 12 released",
            ],
        )
    };
    scenario.forbids.push(unsaid);
    scenario.forbids.push(if late == IRQ_LINE_LATE_SILENT {
        IRQ_LINE_LATE_SIGNALLED
    } else {
        IRQ_LINE_LATE_SILENT
    });
    scenario
}

fn fault_scenario(
    name: &'static str,
    purpose: &'static str,
    features: &'static [&'static str],
    fault: Vec<Expect>,
) -> Scenario {
    let mut expects = vec![contains(HEAP_OK), contains(TRAPS_OK)];
    expects.extend(fault);
    Scenario {
        name,
        purpose,
        kernel_features: features,
        boot_features: &[],
        kernel_image: KernelImage::Built,
        expects,
        exit_code: Some(EXIT_FAILURE),
        forbids_before_input: &[],
        forbids: vec!["NOT FAULTED", "init: all checks passed"],
        input: vec![],
        max_count: &[],
        memory_mib: MEMORY_MIB,
        cpu_flags: &[],
        smp: "",
        machine: "",
        devices: &[],
        slow: false,
        serial: false,
        timeout: None,
        screen: None,
        wall: None,
    }
}

/// Scénario d'un processeur privé d'une protection exigée (propriété
/// `flag` de `-cpu`) : le noyau refuse de démarrer, `panic: unsupported
/// CPU: <what>`, avant la création du premier espace d'adressage.
fn cpu_refusal(
    name: &'static str,
    flag: &'static [&'static str],
    what: &'static str,
    version: &str,
) -> Scenario {
    Scenario {
        name,
        purpose: "processeur privé d'une protection exigée (SMAP, XSAVE) : refus décrit avant toute allocation",
        kernel_features: &[],
        boot_features: &[],
        kernel_image: KernelImage::Built,
        expects: vec![
            contains(&format!("silex {version}")),
            contains(&format!("panic: unsupported CPU: {what}")),
        ],
        exit_code: Some(EXIT_FAILURE),
        forbids_before_input: &[],
        forbids: vec![CAPS_OK, HEAP_OK],
        input: vec![],
        max_count: &[],
        memory_mib: MEMORY_MIB,
        cpu_flags: flag,
        smp: "",
        machine: "",
        devices: &[],
        slow: false,
        serial: false,
        timeout: None,
        screen: None,
        wall: None,
    }
}

/// Ligne du contrôle de la vue utilisateur des tables isolées (jalon 1.5).
pub const KPTI_VIEW_LINE: &str = "kpti: user view holds ";

/// Image de démarrage annoncée par le chargeur sur une page `Loader` du
/// noyau (`what` : `bootinfo`, page du `BootInfo` ; `tables`, table
/// racine) : le noyau la refuse avant toute lecture. Les segments et la
/// pile du noyau sont des régions `Kernel`, déjà refusées par le contrôle
/// des régions.
fn bootimg_over(name: &'static str, what: &str, version: &str) -> Scenario {
    let (feature, refusal): (&'static [&'static str], &str) = if what == "bootinfo" {
        (
            &["selftest-bootimg-over-bootinfo"],
            "panic: boot image: overlaps the boot info",
        )
    } else {
        (
            &["selftest-bootimg-over-tables"],
            "panic: boot image: overlaps the kernel page tables",
        )
    };
    Scenario {
        name,
        purpose: "une image de démarrage annoncée sur la mémoire Loader du noyau lui-même est refusée",
        kernel_features: &[],
        boot_features: feature,
        kernel_image: KernelImage::Built,
        expects: vec![contains(&format!("silex {version}")), contains(refusal)],
        exit_code: Some(EXIT_FAILURE),
        forbids_before_input: &[],
        forbids: vec![BOOTIMG_LINE, HEAP_OK, "bad boot image magic"],
        input: vec![],
        max_count: &[],
        memory_mib: MEMORY_MIB,
        cpu_flags: &[],
        smp: "",
        machine: "",
        devices: &[],
        slow: false,
        serial: false,
        timeout: None,
        screen: None,
        wall: None,
    }
}

/// Démarrage complet avec un mode des tables du noyau imposé par la
/// fonctionnalité `feature` (et `flags` ajoutés au processeur de QEMU) :
/// la ligne `cpu: kpti …` attendue, le contrôle de la vue utilisateur en
/// mode isolé, et l'autotest de l'anneau 3 passé dans ce mode.
fn kpti_scenario(
    name: &'static str,
    feature: &'static [&'static str],
    flags: &'static [&'static str],
    line: &'static str,
    version: &str,
) -> Scenario {
    let isolated = line.starts_with("cpu: kpti on");
    let mut expects = vec![
        contains(&format!("silex {version}")),
        contains(CAPS_OK),
        CPU_LINE,
        contains(line),
        contains(SPEC_LINE),
    ];
    if isolated {
        expects.push(contains(KPTI_VIEW_LINE));
    }
    expects.push(contains(ENTRY_OK));
    // Sans PCID, rien à vider : `pcid: off` ; avec, le contrôle déterministe
    // du vidage (le noyau panique s'il échoue).
    expects.push(contains(if line.contains("no pcid") {
        PCID_OFF
    } else {
        PCID_LINE
    }));
    expects.push(contains(INIT_ENTERED));
    expects.push(contains(INIT_HELLO));
    expects.extend(probe_expectations(false));
    Scenario {
        name,
        purpose: "tables du noyau isolées ou non, imposé : vue utilisateur contrôlée, autotest de l'anneau 3 dans ce mode",
        kernel_features: feature,
        boot_features: &[],
        kernel_image: KernelImage::Built,
        expects,
        exit_code: Some(EXIT_SUCCESS),
        forbids_before_input: &[],
        forbids: if isolated {
            vec!["FAILED"]
        } else {
            vec!["FAILED", KPTI_VIEW_LINE]
        },
        input: vec![],
        max_count: &[],
        memory_mib: MEMORY_MIB,
        cpu_flags: flags,
        smp: "",
        machine: "",
        devices: &[],
        slow: false,
        serial: false,
        timeout: None,
        screen: None,
        wall: None,
    }
}

/// Épreuve des budgets de processeur (`selftest-budget`) dans le mode des
/// tables du noyau de `features` (ligne `kpti` attendue) : une sonde à
/// 20 ms par 100 ms tourne 1 s d'horloge, son temps et ses mises en
/// attente bornés ; seule sur le banc (mesure liée au temps).
fn budget_scenario(
    name: &'static str,
    features: &'static [&'static str],
    kpti: &'static str,
) -> Scenario {
    Scenario {
        name,
        purpose: "budget de processeur : une sonde à 20 ms par 100 ms tourne 1 s d'horloge, son temps et ses mises en attente bornés",
        kernel_features: features,
        boot_features: &[],
        kernel_image: KernelImage::Built,
        expects: vec![contains(kpti), contains(INIT_HELLO), BUDGET_LINE],
        exit_code: Some(EXIT_SUCCESS),
        forbids_before_input: &[],
        forbids: vec!["FAILED"],
        input: vec![],
        max_count: &[],
        memory_mib: MEMORY_MIB,
        cpu_flags: &[],
        smp: "",
        machine: "",
        devices: &[],
        slow: false,
        serial: true,
        timeout: None,
        screen: None,
        wall: None,
    }
}

/// Ligne du chargeur quand le noyau qu'il charge porte la marque d'une
/// construction de test (`basalte_boot_info::is_test_build`).
pub const TEST_KERNEL_LINE: &str = "boot: test kernel";

/// Propriétés du processeur qui retirent `ARCH_CAPABILITIES` et `BHI_CTRL`
/// : sur un hôte Intel sous KVM, le verdict devient IBRS classique (écrit à
/// chaque entrée et sortie), boucle de purge de l'historique des branches
/// et `verw` (`spec: v2 ibrs, …, stale verw[mds…], …, bhi loop`), chemins
/// jamais exécutés sinon ; les scénarios qui les emploient prouvent qu'ils
/// ne fautent pas.
pub const CLASSIC_MITIGATIONS: &[&str] = &["arch-capabilities=off", "bhi-ctrl=off"];

/// Propriétés qui ne retirent que `ARCH_CAPABILITIES` (`BHI_CTRL` gardé,
/// offert explicitement) : IBRS classique, ni IBPB d'entrée ni boucle de
/// purge (`spec: v2 ibrs, …, ret ok, bhi hw`) ; le seul verdict où rien,
/// après l'écriture de `SPEC_CTRL`, ne remettait `eax` et `ecx` à zéro.
pub const IBRS_WITHOUT_LOOP: &[&str] = &["arch-capabilities=off", "bhi-ctrl=on"];

/// NMI reçue à l'anneau 3 pendant une sonde qui tourne avec `AC` levé,
/// dans le mode des tables du noyau de `features` : l'hôte l'envoie par le
/// moniteur de QEMU dès la ligne [`NMI_WAITING`].
fn nmi_scenario(
    name: &'static str,
    features: &'static [&'static str],
    kpti: &'static str,
) -> Scenario {
    Scenario {
        name,
        purpose: "une NMI reçue à l'anneau 3 avec AC levé : piles de secours, clac, vue du noyau, reprise",
        expects: vec![
            contains(kpti),
            contains(INIT_HELLO),
            contains(NMI_WAITING),
            contains(NMI_TAKEN),
        ],
        kernel_features: features,
        input: nmi_inputs(),
        serial: false,
        ..budget_scenario(name, features, kpti)
    }
}

/// Commande `nmi` du moniteur de QEMU (multiplexé avec le port série).
const NMI_COMMAND: &str = "\x01cnmi\r\x01c";

/// NMI de [`nmi_scenario`] : la première 300 ms après [`NMI_WAITING`]
/// (`init` bloque ensuite, la sonde prend le cœur), puis
/// [`NMI_RETRIES`] autres, une toutes les 500 ms. Une NMI qui tombe dans
/// l'anneau 0 (appel en cours, battement) est ignorée par le noyau
/// `selftest-nmi` ; sans les suivantes, le scénario échouait toujours sans
/// KVM (la ligne arrive à l'hôte pendant l'appel qui l'écrit) et
/// échouerait parfois avec.
fn nmi_inputs() -> Vec<Input> {
    let mut inputs =
        vec![Input::on(NMI_WAITING, NMI_COMMAND).after_waiting(Duration::from_millis(300))];
    inputs.extend(
        (0..NMI_RETRIES)
            .map(|_| Input::on("", NMI_COMMAND).after_waiting(Duration::from_millis(500))),
    );
    inputs
}

/// NMI envoyées après la première ([`nmi_inputs`]).
const NMI_RETRIES: usize = 5;

/// Mesures (fonctionnalité `bench`) dans le mode des tables du noyau de
/// `features` : coût des primitives spéculatives, puis appel nul et
/// changements de fil et de processus mesurés par `init` ; seule sur le
/// banc (mesure liée au temps).
fn bench_scenario(
    name: &'static str,
    features: &'static [&'static str],
    kpti: &'static str,
) -> Scenario {
    Scenario {
        name,
        purpose: "mesures : primitives spéculatives, appel nul, changements de fil et de processus",
        expects: vec![
            contains(kpti),
            SPEC_COST_LINE,
            contains(INIT_HELLO),
            BENCH_LINE,
            BENCH_IPC_LINE,
        ],
        kernel_features: features,
        ..budget_scenario(name, features, kpti)
    }
}

/// Banc de l'aller-retour d'un message (fonctionnalité `ipc-bench`, jalon
/// 1.6), seul sur le banc : isolation des tables forcée (`test-kpti-on`)
/// ou retirée (`test-kpti-off`), la ligne `ipc:` doit écrire ce mode ;
/// `spec: cost …` (écrite au démarrage, avant `init`) donne le prix de
/// chaque primitive.
fn ipc_bench_scenario(name: &'static str, kpti_on: bool) -> Scenario {
    let (features, kpti, wrong): (&'static [&'static str], _, _) = if kpti_on {
        (
            &["ipc-bench", "test-kpti-on"],
            "cpu: kpti on (",
            ", kpti off, pcid ",
        )
    } else {
        (
            &["ipc-bench", "test-kpti-off"],
            "cpu: kpti off (forced)",
            ", kpti on, pcid ",
        )
    };
    Scenario {
        name,
        purpose: "aller-retour d'un message : médiane de 100 000 appels de 8 octets, protections écrites",
        expects: vec![
            contains(kpti),
            SPEC_COST_LINE,
            contains(INIT_HELLO),
            IPC_ROUND_TRIP_LINE,
            IPC_DIRECT_LINE,
            IPC_REVOKE_LINE,
        ],
        forbids: vec!["FAILED", wrong],
        ..budget_scenario(name, features, kpti)
    }
}

/// Décomposition du coût d'un passage dans le noyau (fonctionnalité
/// `bench-trace`) : les mesures de [`bench_scenario`], puis une ligne
/// `trace:` par genre d'appel suivi (appel nul, `call`, `reply_receive`).
fn bench_trace_scenario(
    name: &'static str,
    features: &'static [&'static str],
    kpti: &'static str,
) -> Scenario {
    let mut s = bench_scenario(name, features, kpti);
    s.purpose = "décomposition du coût d'un passage dans le noyau : appel nul, call, reply_receive";
    s.expects.push(Expect::Contains("trace: null ".to_string()));
    s.expects.push(TRACE_CALL_LINE);
    s.expects.push(TRACE_REPLY_RECEIVE_LINE);
    s
}

/// Le scénario `s` sur `cpus` processeurs (`BASALTE_TEST_SMP`, 0.16.0),
/// s'il ne fixe pas les siens : sa ligne d'un seul processeur devient
/// celle des `cpus`, et un processeur qui ne démarre pas le fait échouer.
/// `"1"` ou un scénario à `-smp` fixé : inchangé.
/// `heap-scale` compare deux tas au chronomètre : exécuté seul (un autre
/// scénario en même temps mesurait l'hôte, pas le tas). Le délai commun
/// suffit : onze mesures de chaque tas, sans KVM, prennent environ 50 s
/// sur la seconde machine, sous les 90 s du délai sans KVM.
fn heap_scale_alone(s: Scenario) -> Scenario {
    Scenario { serial: true, ..s }
}

pub fn on_cpus(mut s: Scenario, cpus: &'static str) -> Scenario {
    if !s.smp.is_empty() || cpus == "1" {
        return s;
    }
    s.smp = cpus;
    let line = format!("smp: {cpus} cpus online, tsc skew < ");
    for e in &mut s.expects {
        if *e == contains(SMP_ONE) {
            *e = Expect::Contains(line.clone());
        }
    }
    smp_on(&mut s.expects, cpus, false);
    s.forbids.push(SMP_NOT_STARTED);
    s
}

fn contains(text: &str) -> Expect {
    Expect::Contains(text.to_string())
}

/// Ligne du pilote `iommu-edu` sur plusieurs cœurs, interruptions non
/// remappées (0.36.0, constat C2 de l'audit).
pub const STRAYS_THROTTLED: &str =
    "edu: one stray MSI holds nothing back on another cpu, a flood is throttled";

/// Ligne du pilote `iommu-edu` : un MSI dirigé vers chacun des `cpus`
/// cœurs, reçu par lui seul (0.26.0, K6).
pub fn directed_line(cpus: u64) -> String {
    format!("edu: MSI directed to each of {cpus} cpus, taken there only")
}

/// Taille de la pile de chacun des autres cœurs (`CPU_STACK_PAGES` du
/// noyau, 0.25.0).
pub const CPU_STACK_BYTES: u64 = 64 * 4096;

/// Les scénarios de test, pour la version `version` du système.
pub fn scenarios(version: &str) -> Vec<Scenario> {
    let mut all = listed_scenarios(version);
    // `spec-ibrs` : `boot` sur un processeur privé d'`ARCH_CAPABILITIES` et
    // de `BHI_CTRL`, après `nmi-user-ibrs`.
    let spec_ibrs = Scenario {
        name: "spec-ibrs",
        purpose: "processeur privé d'ARCH_CAPABILITIES et de BHI_CTRL : IBRS classique, purge de l'historique, verw exécutés à chaque passage",
        cpu_flags: CLASSIC_MITIGATIONS,
        smp: "",
        machine: "",
        devices: &[],
        ..all[0].clone()
    };
    let at = all
        .iter()
        .position(|s| s.name == "nmi-user-ibrs")
        .map_or(all.len(), |i| i + 1);
    // `spec-ibrs-hw` : IBRS classique sans IBPB d'entrée ni boucle de
    // purge (`BHI_CTRL` gardé) : les registres écrits par `wrmsr` doivent
    // être remis à zéro quel que soit le verdict (re-relecture, N1).
    let spec_ibrs_hw = Scenario {
        name: "spec-ibrs-hw",
        purpose: "processeur privé d'ARCH_CAPABILITIES, BHI_CTRL gardé : IBRS classique sans IBPB d'entrée ni boucle de purge",
        cpu_flags: IBRS_WITHOUT_LOOP,
        smp: "",
        machine: "",
        devices: &[],
        ..spec_ibrs.clone()
    };
    all.insert(at, spec_ibrs);
    all.insert(at + 1, spec_ibrs_hw);
    // Jalon 1.8 : `boot` sur 2, 4 et 8 processeurs, tous en service (2 :
    // 0.16.0, les fils répartis).
    for (name, purpose, smp, line) in [
        (
            "boot-smp2",
            "démarrage complet sur 2 processeurs : les fils des processus répartis sur les deux",
            "2",
            "smp: 2 cpus online, tsc skew < ",
        ),
        (
            "boot-smp4",
            "démarrage complet sur 4 processeurs : tous en service, horloges accordées",
            "4",
            "smp: 4 cpus online, tsc skew < ",
        ),
        (
            "boot-smp8",
            "démarrage complet sur 8 processeurs : tous en service, horloges accordées",
            "8",
            "smp: 8 cpus online, tsc skew < ",
        ),
    ] {
        // Seuls : l'accélération exigée dépend des cœurs libres de l'hôte.
        let mut s = Scenario {
            name,
            purpose,
            smp,
            machine: "",
            serial: true,
            ..all[0].clone()
        };
        for e in &mut s.expects {
            if *e == contains(SMP_ONE) {
                *e = contains(line);
            }
        }
        smp_on(&mut s.expects, smp, true);
        // Pile de chaque autre cœur mesurée à la fin d'`init` (0.25.0).
        s.expects.push(Expect::AllOf(vec![
            "stack: cpu 1 ".to_string(),
            format!(" bytes used of {CPU_STACK_BYTES}"),
        ]));
        s.forbids.push(SMP_NOT_STARTED);
        all.push(s);
    }
    // 0.26.0 (K6) : `iommu` et `iommu-none` sur 4 cœurs, un MSI dirigé
    // vers chacun, reçu par lui seul.
    for (name, smp_name, purpose) in [
        (
            "iommu",
            "iommu-smp4",
            "comme iommu sur 4 processeurs : un MSI de edu dirigé vers chaque cœur par la table de remappage, reçu par ce cœur seul",
        ),
        (
            "iommu-none",
            "iommu-none-smp4",
            "comme iommu-none sur 4 processeurs : un MSI de edu dirigé vers chaque cœur par son message compatible, reçu par ce cœur seul",
        ),
    ] {
        let at = all.iter().position(|s| s.name == name).expect(name);
        let mut s = on_cpus(all[at].clone(), "4");
        s.name = smp_name;
        s.purpose = purpose;
        for e in &mut s.expects {
            if *e == contains(&directed_line(1)) {
                *e = contains(&directed_line(4));
            }
        }
        if smp_name == "iommu-none-smp4" {
            // 0.36.0 (audit, C2) : la suite de la ligne des MSI dirigés.
            let after = s
                .expects
                .iter()
                .position(|e| *e == contains(&directed_line(4)));
            s.expects
                .insert(after.expect("directed MSI") + 1, contains(STRAYS_THROTTLED));
        }
        all.insert(at + 1, s);
    }
    // 0.36.0 (audit, B5) : un enfant tué pendant que sa ligne s'écrit.
    let at = all.iter().position(|s| s.name == "spawn").expect("spawn");
    let mut s = on_cpus(all[at].clone(), "4");
    s.name = "spawn-smp4";
    s.purpose = "comme spawn sur 4 processeurs : un enfant tué par un autre cœur pendant que le noyau écrit sa ligne, verrou rendu, ne reprend jamais";
    all.insert(at + 1, s);
    // 0.38.0 (OB-6) : les tenants écrivent pendant la révocation, chacun
    // sur son cœur.
    let at = all
        .iter()
        .position(|s| s.name == "memory-revoke")
        .expect("memory-revoke");
    let mut s = on_cpus(all[at].clone(), "4");
    s.name = "memory-revoke-smp4";
    s.purpose = "comme memory-revoke sur 4 processeurs : les trois tenants écrivent sur d'autres cœurs au moment même de la révocation, et d'autres se voient refuser la mémoire entre deux passes";
    s.expects.insert(
        s.expects.len() - 3,
        contains(
            "revoke-probe: other cores were refused between two steps, before the call returned",
        ),
    );
    all.insert(at + 1, s);
    // 0.36.0 (audit, D-4) : `quota-exhaust` avec une IOMMU.
    let at = all
        .iter()
        .position(|s| s.name == "quota-exhaust")
        .expect("quota-exhaust");
    let mut s = all[at].clone();
    s.name = "quota-exhaust-iommu";
    s.purpose = "comme quota-exhaust avec une IOMMU : quota épuisé, le noyau trouve encore une table de contexte pour chacun des 256 bus";
    // Sans remappage, dit exprès (selon sa version, QEMU le met de lui-même) :
    // `init` y vérifie des messages au format compatible.
    s.devices = &["intel-iommu,intremap=off"];
    let line = s.expects.iter().position(|e| *e == contains(COST_LINE));
    s.expects.insert(
        line.expect("cost line"),
        contains("quota: 256 context tables taken at exhaustion, one per bus"),
    );
    all.insert(at + 1, s);
    // 0.36.0 (audit, A-2, A-3, D-6, E-1) : le pire état de départ.
    let mut s = supervisor_fault_scenario(
        "adverse-start",
        "le pire état laissé au noyau : sysenter ouvert et table locale chargée, refermés ; CR0.WP et CR0.NE baissés, relevés (écriture dans une page scellée : faute décrite) ; unité de l'IOMMU aux registres hors de leur page, refusée ; rdrand et rdseed constants, écartés, deux placements différents",
        &["selftest-adverse"],
        "adverse: writing to the sealed page 0x",
        "(protection violation, write, supervisor)",
        "NOT ENFORCED",
    );
    s.devices = &["intel-iommu,intremap=on"];
    s.machine = "kernel-irqchip=split";
    // Avant `heap: ok`, et la course va jusqu'au bout d'`init`.
    s.expects.insert(
        0,
        contains("adverse: sysenter open, ldtr 0x8, cr0.wp and cr0.ne off"),
    );
    let sealed = s.expects.split_off(3);
    s.expects.extend(
        [
            "iommu: none, a unit's registers span pages, DMA not confined",
            "entry: ok",
            "aslr: no rdrand, weak entropy",
            "aslr: two placements differ with constant generators",
            "init: all checks passed",
        ]
        .map(contains),
    );
    s.expects.extend(sealed);
    s.forbids.retain(|f| *f != "init: all checks passed");
    all.push(s);
    let mut s = fault_scenario(
        "no-nxe",
        "EFER.NXE baissé : le noyau s'arrête plutôt que de tourner sans page non exécutable",
        &["selftest-no-nxe"],
        vec![],
    );
    // Arrêt avant le tas.
    s.expects = vec![contains(
        "panic: cpu: EFER.NXE is off, no page is non-executable",
    )];
    all.push(s);
    // 0.36.0 (relecture, M2) : la NMI forgée, tables isolées. Le noyau relit
    // à chaque changement d'espace ce que la vue utilisateur montre de la
    // pile des NMI.
    let at = all
        .iter()
        .position(|s| s.name == "iommu-none")
        .expect("iommu-none");
    let mut s = all[at].clone();
    s.name = "iommu-none-kpti";
    s.purpose = "comme iommu-none, tables isolées : une NMI forgée ne laisse aucun registre dans la vue utilisateur";
    s.kernel_features = &["test-kpti-on"];
    s.forbids.push("cpu: kpti off");
    all.insert(at + 1, s);
    // 0.42.1 (relecture, G1 et G2) : la même image, qu'une plage réservée
    // recouvre en partie.
    let at = all
        .iter()
        .position(|s| s.name == "iommu-inherited-screen")
        .expect("iommu-inherited-screen");
    let mut s = all[at].clone();
    s.name = "iommu-inherited-overlap";
    s.purpose = "comme iommu-inherited-screen, une plage réservée au nom des deux cartes recouvrant presque toute l'image, élargie à des tranches de 2 Mio que les domaines partagent : elle n'y écrit pas plus, et l'edu voisin ne l'y lit ni dans le domaine commun ni une fois attaché";
    s.kernel_features = &["selftest-display-overlap", "selftest-display-regions"];
    // Les pages qui bordent la mémoire volée sont ici dans l'image.
    s.expects
        .retain(|e| *e != contains("iommu: blocked read by 00:02.0"));
    s.max_count = &[("iommu: blocked ", 5)];
    let on = s.expects.iter().position(|e| *e == contains(IOMMU_ON));
    let on = on.expect("ligne de l'IOMMU");
    s.expects[on] = contains("translation on (4 levels), common domain: 1 reserved range");
    s.expects.insert(
        on,
        contains("overlaps the firmware image, kept read-only for 00:02.0"),
    );
    all.insert(at + 1, s);
    // 0.44.0 (demandes 1 et 2 du pilote Intel) : le tampon d'écran au début de
    // la mémoire volée, la table d'adresses juste avant.
    let at = all
        .iter()
        .position(|s| s.name == "display-regions")
        .expect("display-regions");
    let mut open = all[at].clone();
    open.name = "display-over-screen";
    open.purpose = "mémoire volée simulée qui commence par le tampon d'écran, table d'adresses juste avant : la première se dérive d'un seul tenant en écriture combinée, tampon compris, et la seconde est refusée sans IOMMU, car qui l'écrit choisit ce que la carte atteint";
    open.boot_features = &["selftest-reserved-framebuffer"];
    open.forbids.retain(|f| *f != "refused (");
    open.forbids.push("devices: display address table 0x");
    open.expects.insert(
        1,
        contains("devices: display address table refused (the card's DMA is not confined)"),
    );
    let last = open.expects.len() - 1;
    open.expects.insert(
        last,
        contains("devices: display stolen memory holds the whole screen, both derived write-combining, as the kernel window"),
    );
    // L'autotest dit l'écran avant la plage qui le contient.
    open.expects.swap(last, last - 1);
    let mut confined = open.clone();
    confined.name = "display-table";
    confined.purpose = "comme display-over-screen, la traduction de l'IOMMU en marche : la table d'adresses se dérive aussi, en mémoire sans cache";
    // Comme quota-exhaust-iommu.
    confined.devices = &["intel-iommu,intremap=off"];
    confined.forbids.pop();
    confined.forbids.push("refused (");
    confined.expects.remove(1);
    let last = confined.expects.len() - 1;
    confined.expects.insert(
        last,
        Expect::AllOf(vec![
            "devices: display address table 0x".to_string(),
            " derivable".to_string(),
        ]),
    );
    // 0.44.1 (relecture) : les registres relevés sur la machine d'essai,
    // décodés comme ceux d'une vraie carte.
    let mut recorded = all[at].clone();
    recorded.name = "display-recorded";
    recorded.purpose = "registres de la carte graphique de la machine d'essai, tels que relevés, décodés de l'espace de configuration au premier BAR : table d'adresses et mémoire volée se dérivent à leur vraie place, sans les 4 Mio que la carte se réserve, et l'IOMMU laisse la carte lire l'ensemble";
    recorded.kernel_features = &["selftest-display-registers"];
    recorded.devices = confined.devices;
    let last = recorded.expects.pop().expect("fin d'init");
    recorded.expects.truncate(1);
    recorded.expects.extend([
        contains("iommu: display 00:02.0 keeps reading 0x60000000-0x68800000, the firmware image"),
        contains("devices: display stolen memory 0x60800000-0x68400000 derivable"),
        contains("devices: display address table 0x60000000-0x60800000 derivable"),
        last,
    ]);
    all.splice(at + 1..at + 1, [open, confined, recorded]);
    // 0.41.0 (D-ESSAI-CONSOLE) : le noyau d'essai qui ne peint pas, jusqu'au
    // repos puis dans une panique.
    for (base, name, purpose, features, last) in [
        (
            "service-log",
            "quiet-screen",
            "noyau d'essai trial-quiet-screen : tout le démarrage et un service qui écrit au journal, sans que le noyau dessine une ligne ni un jalon à l'écran",
            &["trial-quiet-screen"] as &'static [&'static str],
            KERNEL_IDLE,
        ),
        (
            "screen-panic",
            "quiet-screen-panic",
            "noyau d'essai trial-quiet-screen : une panique va au journal, l'écran n'en montre rien",
            &[
                "selftest-panic",
                "selftest-panic-hold",
                "trial-quiet-screen",
            ],
            PANIC_HOLD,
        ),
    ] {
        let at = all.iter().position(|s| s.name == base).expect(base);
        let mut s = all[at].clone();
        s.name = name;
        s.purpose = purpose;
        s.kernel_features = features;
        let banner = s.expects.iter().position(|e| *e == contains("screen: "));
        let quiet = contains(", never drawn by this trial kernel (buffer at 0x");
        match banner {
            Some(at) => s.expects[at] = quiet,
            None => s.expects.insert(2, quiet),
        }
        s.forbids.retain(|f| *f != TEST_KERNEL_LINE);
        if let Some(screen) = &mut s.screen {
            screen.kind = ScreenKind::Untouched(last);
        }
        all.insert(at + 1, s);
    }
    // 0.42.0 (D-ESSAI-RETOUR) : le noyau d'essai qui redémarre toujours.
    let named = |all: &[Scenario], name: &str| {
        let found = all.iter().find(|s| s.name == name);
        found.expect("scénario de base").clone()
    };
    let mut s = named(&all, "diag-rest");
    s.name = "trial-deadline";
    s.purpose = "noyau d'essai trial-deadline (échéance ramenée à 8 s) : un système au repos, que rien n'arrête, redémarre à l'échéance, à l'horloge de l'hôte";
    s.kernel_features = &["selftest-trial-short", "trial-deadline"];
    s.expects = vec![
        contains(TRIAL_ARMED_SHORT),
        contains(KERNEL_IDLE),
        contains(TRIAL_REACHED),
    ];
    s.wall = Some(WallCheck {
        from: TRIAL_ARMED_SHORT,
        to: TRIAL_REACHED.to_string(),
        min: Duration::from_millis(7_950),
        max: Duration::from_secs(20),
    });
    let mut frozen = s.clone();
    frozen.name = "trial-frozen";
    frozen.purpose = "noyau d'essai trial-deadline : un cœur figé, interruptions masquées, tient le verrou du noyau et les autres l'attendent ; c'est l'un d'eux qui redémarre la machine à l'échéance";
    frozen.kernel_features = &[
        "selftest-trial-frozen",
        "selftest-trial-short",
        "trial-deadline",
    ];
    frozen.expects[1] = contains("trial: cpu 1 frozen, holding the kernel lock");
    frozen.expects[2] = contains(TRIAL_REACHED_WAITING);
    frozen.smp = "4";
    let mut panic = named(&all, "diag-panic-early");
    panic.name = "trial-panic";
    panic.purpose = "noyau d'essai trial-deadline : une panique, avant même la minuterie, redémarre la machine aussitôt";
    panic.kernel_features = &["selftest-panic", "trial-deadline"];
    let mut end = named(&all, "diag-panic-early");
    end.name = "trial-end";
    end.purpose = "noyau d'essai trial-deadline : init fini, le noyau redémarre la machine au lieu de s'arrêter";
    // Les deux constructions d'essai réunies, comme sur la machine d'essai.
    end.kernel_features = &["trial-deadline", "trial-quiet-screen"];
    end.expects = vec![
        contains(", never drawn by this trial kernel (buffer at 0x"),
        contains("diagnostic: trial deadline 240 s"),
        contains("init: all checks passed"),
        contains("diagnostic: the kernel has nothing left to run, warm reboot"),
    ];
    end.forbids = vec!["FAILED", "panic:", DIAGNOSTIC_STUCK, TRIAL_REACHED];
    // 0.42.1 (relecture, I4) : la troisième panique n'écrit plus rien, même
    // si aucun redémarrage ne prend avant la triple faute.
    let mut silent = panic.clone();
    silent.name = "trial-panic-silent";
    silent.purpose = "noyau d'essai trial-deadline : une panique qui en lève une autre à chaque fois, ni le port ni l'ACPI ne répondant : la troisième redémarre la machine par une triple faute, sans plus toucher à la console";
    silent.kernel_features = &["selftest-panic", "selftest-panic-nested", "trial-deadline"];
    silent.expects = vec![contains("panic: nested, screen given up")];
    silent.forbids = vec!["nothing left to run", DIAGNOSTIC_STUCK];
    all.extend([s, frozen, panic, silent, end]);
    // 0.25.0 : débordement de la pile du cœur 2, ou de sa pile de secours
    // des NMI, nommé par la panique ; les autres cœurs s'arrêtent.
    let other = all
        .iter()
        .position(|s| s.name == "panic-smp4-other")
        .expect("panic-smp4-other");
    for (i, (name, purpose, feature, stack)) in [
        (
            "stack-overflow-cpu",
            "débordement de la pile d'un autre cœur que le cœur 0 : double faute nommée, les autres cœurs arrêtés",
            &["selftest-stack-overflow-cpu"] as &'static [&'static str],
            "",
        ),
        (
            "stack-overflow-ist",
            "débordement d'une pile de secours d'un autre cœur : double faute nommée, les autres cœurs arrêtés",
            &["selftest-stack-overflow-ist"],
            " IST 2",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let s = Scenario {
            name,
            purpose,
            kernel_features: feature,
            expects: vec![
                contains("smp: 4 cpus online"),
                contains(&format!("stack-overflow: recursing on cpu 2{stack}")),
                Expect::AllOf(vec![
                    "panic: kernel stack overflow (cr2 0x".to_string(),
                    format!(", cpu 2 {}): double fault at rip 0x", if stack.is_empty() { "stack" } else { "IST 2" }),
                ]),
                contains(SMP_OTHERS_STOPPED),
            ],
            ..all[other].clone()
        };
        all.insert(other + 1 + i, s);
    }
    // Isolation des tables forcée : pages d'entrée, GDT et piles de
    // secours de chaque processeur dans la vue utilisateur commune.
    let mut kpti = Scenario {
        name: "boot-smp4-kpti",
        purpose: "démarrage complet sur 4 processeurs avec l'isolation des tables forcée : la vue utilisateur porte les pages d'entrée de chaque processeur et passe son contrôle",
        kernel_features: &["test-kpti-on"],
        smp: "4",
        machine: "",
        devices: &[],
        serial: true,
        ..all[0].clone()
    };
    for e in &mut kpti.expects {
        if *e == contains(SMP_ONE) {
            *e = contains("smp: 4 cpus online, tsc skew < ");
        }
    }
    smp_on(&mut kpti.expects, "4", true);
    // La ligne `cpu: kpti on (` précède des attentes ordonnées de `boot` :
    // son contraire est interdit.
    kpti.forbids.push("cpu: kpti off");
    kpti.forbids.push(SMP_NOT_STARTED);
    all.push(kpti);
    all.push(Scenario {
        name: "no-trampoline",
        purpose: "aucune page basse pour le code d'entrée des autres processeurs : le noyau le dit et reste sur un seul",
        kernel_features: &["selftest-no-low-memory"],
        expects: vec![
            contains(SMP_NO_TRAMPOLINE),
            contains(SMP_ONE),
            contains(ALL_PASSED),
        ],
        forbids: vec!["panic:", "FAILED", "cpus online", SMP_NOT_STARTED],
        smp: "4",
        machine: "",
        devices: &[],
        ..all[0].clone()
    });
    all
}

/// Les scénarios écrits un à un (voir [`scenarios`]).
fn listed_scenarios(version: &str) -> Vec<Scenario> {
    vec![
        Scenario {
            name: "boot",
            purpose: "démarrage complet : bannière, mémoire, contrôles de pagination, sans menu",
            kernel_features: &[],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: {
                let mut expects = vec![
                    // Noyau de test (appels de développement) : le chargeur
                    // l'annonce avant de le lancer, jamais pour le noyau de
                    // `dist`.
                    contains(TEST_KERNEL_LINE),
                    contains(&format!("silex {version}")),
                    contains(KERNEL_DEVELOPMENT),
                    // Au plus la mémoire de la machine virtuelle.
                    Expect::UsableMib {
                        min: 128,
                        max: u64::from(MEMORY_MIB),
                    },
                    contains("paging: lower half unmapped"),
                    Expect::AtLeast {
                        text: ALIASES_CHECKED,
                        min: MIN_ALIAS_PAGES,
                    },
                    contains(NON_RAM_UNMAPPED),
                    contains(USABLE_MAPPED),
                    contains(BOOTIMG_LINE),
                    contains(TIME_LINE),
                    // Au moins le minimum de mémoire utilisable, moins les
                    // métadonnées de l'allocateur (12 octets par trame).
                    Expect::Frames {
                        min: MIN_BOOT_FRAMES,
                        max: frames_of(MEMORY_MIB),
                    },
                    contains(DMA_LINE),
                    contains(HEAP_OK),
                    contains(TRAPS_OK),
                    contains(IOAPIC_MASKED),
                    TSC_LINE,
                    contains(APIC_X2APIC),
                    contains(TIMER_OK),
                    contains(SMP_ONE),
                    contains(ACPI_COPY_LINE),
                    contains(DMESG_READABLE),
                    contains(FB_LINE),
                    ECAM_DERIVABLE,
                    contains(CAPS_OK),
                    CPU_LINE,
                    contains(KPTI_LINE),
                    contains(SPEC_LINE),
                    contains(ENTRY_OK),
                    contains(PCID_LINE),
                    contains(INIT_ENTERED),
                    contains(INIT_HELLO),
                    // V2 : `probes` ne se relance pas, `init` ne garde aucune
                    // capacité de départ — fermées avant de le démarrer.
                    contains(START_CAPS_NONE_KEPT),
                ];
                expects.extend(probe_expectations(true));
                expects
            },
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec![
                "FAILED",
                ACPI_SKIPPED,
                FB_NONE,
                DEVICES_NONE,
                MENU_TITLE,
                DMA_NONE,
                "memory: map truncated",
                UNMAPPED_RESERVED,
            ],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "panic",
            purpose: "une panique du noyau sort sur le port série et arrête QEMU en échec",
            kernel_features: &["selftest-panic"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![contains("panic: selftest")],
            exit_code: Some(EXIT_FAILURE),
            forbids_before_input: &[],
            forbids: vec![],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "panic-smp4",
            purpose: "panique du cœur 0 sur 4 processeurs : les trois autres s'arrêtent sur la NMI qu'il leur envoie avant qu'il n'écrive, une seule panique est décrite",
            kernel_features: &["selftest-panic-smp"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains("smp: 4 cpus online"),
                contains("panic: selftest on cpu 0"),
                contains(SMP_OTHERS_STOPPED),
            ],
            exit_code: Some(EXIT_FAILURE),
            forbids_before_input: &[],
            // Un cœur non arrêté décrirait la NMI comme une trappe fatale :
            // seconde panique, écran abandonné.
            forbids: vec!["FAILED", SCREEN_GIVEN_UP],
            input: vec![],
            max_count: &[("panic: ", 1)],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "4",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "panic-smp4-other",
            purpose: "panique d'un autre cœur que le cœur 0 pendant que celui-ci poursuit le démarrage : les trois autres, cœur 0 compris, s'arrêtent, une seule panique est décrite",
            kernel_features: &["selftest-panic-other"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains("smp: 4 cpus online"),
                contains("panic: selftest on cpu 2"),
                contains(SMP_OTHERS_STOPPED),
            ],
            exit_code: Some(EXIT_FAILURE),
            forbids_before_input: &[],
            // Un cœur non arrêté décrirait la NMI comme une trappe fatale :
            // seconde panique, écran abandonné.
            forbids: vec!["FAILED", SCREEN_GIVEN_UP],
            input: vec![],
            max_count: &[("panic: ", 1)],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "4",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "lowhalf",
            purpose: "la moitié basse n'est plus projetée : lire 0x1000 est une faute de page décrite",
            kernel_features: &["selftest-lowhalf"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains("paging: lower half unmapped"),
                contains("lowhalf: probing"),
                Expect::EndsWith {
                    texts: vec!["panic: page fault at rip ".to_string()],
                    end: ", error 0x0 (not present, read, supervisor), cr2 0x1000".to_string(),
                },
            ],
            exit_code: Some(EXIT_FAILURE),
            forbids_before_input: &[],
            forbids: vec!["lowhalf: STILL MAPPED", "init: all checks passed"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "truncate",
            purpose: "une carte mémoire tronquée est signalée sans empêcher le démarrage",
            kernel_features: &[],
            // Tableau des régions réduit à quelques entrées par le chargeur :
            // le noyau reçoit une carte tronquée, l'annonce, et démarre.
            boot_features: &["selftest-truncate"],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(&format!("silex {version}")),
                // Seules les premières régions (mémoire basse) sont décrites.
                Expect::UsableMib { min: 1, max: 32 },
                contains("memory: map truncated"),
                contains("paging: lower half unmapped"),
                Expect::AtLeast {
                    text: ALIASES_CHECKED,
                    min: MIN_ALIAS_PAGES,
                },
                contains(NON_RAM_SKIPPED_TRUNCATED),
                contains(USABLE_MAPPED),
                contains(BOOTIMG_LINE),
                contains(TIME_LINE),
                Expect::Frames {
                    min: MIN_FRAMES,
                    max: frames_of(MEMORY_MIB),
                },
                contains(DMA_NONE),
                contains(HEAP_OK),
                contains(DEVICES_MAP_INCOMPLETE),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec![MENU_TITLE, DMA_LINE, UNMAPPED_RESERVED, NON_RAM_UNMAPPED],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "unmapped",
            purpose: "une région de mémoire vive non projetée est transmise réservée",
            kernel_features: &[],
            // Plus grande région `Usable` de la carte finale donnée pour non
            // projetée par le chargeur : seule l'entrée de la décision
            // change, le déclassement et sa transmission sont les vrais.
            boot_features: &["selftest-unmapped"],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(&format!("silex {version}")),
                // La région rendue `Reserved` ne compte plus : moins que le
                // minimum du scénario `boot` (la moitié de la machine).
                Expect::UsableMib {
                    min: 1,
                    max: u64::from(MEMORY_MIB) / 2 - 1,
                },
                contains(UNMAPPED_RESERVED),
                contains("paging: lower half unmapped"),
                Expect::AtLeast {
                    text: ALIASES_CHECKED,
                    min: MIN_ALIAS_PAGES,
                },
                contains(NON_RAM_UNMAPPED),
                contains(USABLE_MAPPED),
                contains(BOOTIMG_LINE),
                contains(TIME_LINE),
                Expect::Frames {
                    min: MIN_FRAMES,
                    max: frames_of(MEMORY_MIB),
                },
                contains(DMA_NONE),
                contains(HEAP_OK),
                contains(DEVICES_MAP_INCOMPLETE),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec![MENU_TITLE, DMA_LINE, "memory: map truncated"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "oom",
            purpose: "le noyau épuise ses trames : refus propre, tas qui renvoie nul, tout rendu",
            kernel_features: &["selftest-oom"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(&format!("silex {version}")),
                Expect::Frames {
                    min: MIN_BOOT_FRAMES,
                    max: frames_of(MEMORY_MIB),
                },
                contains(HEAP_OK),
                // Toutes les trames libres, au moins le minimum du scénario
                // `boot` (moins les pages gardées par le tas).
                Expect::AtLeast {
                    text: "oom: ",
                    min: MIN_BOOT_FRAMES - 64,
                },
                contains("oom: all frames returned"),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec![MENU_TITLE],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "quota-exhaust",
            purpose: "un processus épuise son quota en pages prises une à une, sans que l'allocateur ne manque avant",
            kernel_features: &["selftest-quota"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(&format!("silex {version}")),
                Expect::Frames {
                    min: MIN_BOOT_FRAMES,
                    max: frames_of(MEMORY_MIB),
                },
                contains(HEAP_OK),
                contains(CAPS_OK),
                contains(COST_LINE),
                QUOTA_RESERVE_LINE,
                QUOTA_LINE,
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec![MENU_TITLE],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "heap-guard",
            purpose: "le tas refuse proprement au-delà de KERNEL_HEAP_MAX, trames libres à l'appui",
            kernel_features: &["selftest-heap-guard"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(&format!("silex {version}")),
                contains(HEAP_OK),
                Expect::AtLeast {
                    text: "heap-guard: refused after ",
                    min: HEAP_GUARD_MIN_MIB,
                },
                contains("heap-guard: all pages returned"),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec![MENU_TITLE],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        fault_scenario(
            "page-fault",
            "lire une adresse non projetée est une faute de page décrite, cr2 compris",
            &["selftest-page-fault"],
            vec![
                contains("page-fault: reading 0xffffffffd1000000"),
                Expect::EndsWith {
                    texts: vec!["panic: page fault at rip ".to_string()],
                    end: ", error 0x0 (not present, read, supervisor), cr2 0xffffffffd1000000"
                        .to_string(),
                },
            ],
        ),
        fault_scenario(
            "divide-error",
            "une division par zéro est une exception décrite",
            &["selftest-divide-error"],
            vec![
                contains("divide-error: dividing by zero"),
                contains("panic: divide error at rip 0x"),
            ],
        ),
        fault_scenario(
            "stack-overflow",
            "un débordement de la pile du noyau est une double faute décrite depuis sa pile de secours",
            &["selftest-stack-overflow"],
            vec![
                contains("stack-overflow: recursing"),
                Expect::AllOf(vec![
                    "panic: kernel stack overflow (cr2 0xffffffffc8000".to_string(),
                    ", cpu 0 stack): double fault at rip 0x".to_string(),
                    ", error 0x0".to_string(),
                ]),
            ],
        ),
        Scenario {
            name: "interrupt-17",
            purpose: "une interruption matérielle sur un vecteur étranger (17, 21, 16, 32, 255) est comptée et close, le noyau démarre jusqu'au bout",
            kernel_features: &["selftest-interrupt-17"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(HEAP_OK),
                contains(TRAPS_OK),
                contains("interrupt-17: sending"),
                contains(INTERRUPT_17_LINE),
                contains(CAPS_OK),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec!["panic:"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        fault_scenario(
            "early-vector-32",
            "le vecteur de la minuterie avant la prise en main de l'APIC est une interruption inattendue",
            &["selftest-early-vector-32"],
            vec![
                contains("early-vector-32: raising"),
                contains("panic: unexpected interrupt (vector 32) at rip 0x"),
            ],
        ),
        Scenario {
            name: "ioapic-unmasked",
            purpose: "une broche d'IOAPIC laissée active par le micrologiciel est trouvée et masquée",
            kernel_features: &["selftest-ioapic-unmasked"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(HEAP_OK),
                contains(TRAPS_OK),
                contains("ioapic-unmasked: pin 23 unmasked"),
                contains(IOAPIC_ONE_UNMASKED),
                contains(CAPS_OK),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec![IOAPIC_MASKED],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "no-x2apic",
            purpose: "processeur sans x2APIC : l'APIC local est pris en mode xAPIC, registres projetés",
            kernel_features: &[],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(HEAP_OK),
                contains(TRAPS_OK),
                TSC_LINE,
                contains(APIC_XAPIC),
                contains(TIMER_OK),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec!["apic: x2apic"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &["x2apic=off"],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        cpu_refusal("no-smap", &["smap=off"], "no SMAP", version),
        cpu_refusal("no-xsave", &["xsave=off"], "no XSAVE", version),
        Scenario {
            name: "invalid-init",
            purpose: "une image de démarrage valide dont init n'est pas un exécutable indépendant de la position est refusée",
            kernel_features: &[],
            boot_features: &[],
            kernel_image: KernelImage::InvalidInit,
            expects: vec![
                contains(&format!("silex {version}")),
                contains("panic: boot image: init: bad ELF magic"),
            ],
            exit_code: Some(EXIT_FAILURE),
            forbids_before_input: &[],
            forbids: vec![BOOTIMG_LINE, HEAP_OK],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "corrupt-boot-image",
            purpose: "une image de démarrage invalide est refusée par le noyau avant toute lecture d'init",
            kernel_features: &[],
            boot_features: &[],
            kernel_image: KernelImage::CorruptBootImage,
            expects: vec![
                contains(&format!("silex {version}")),
                contains("panic: boot image: bad boot image magic"),
            ],
            exit_code: Some(EXIT_FAILURE),
            forbids_before_input: &[],
            forbids: vec![BOOTIMG_LINE, HEAP_OK],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        bootimg_over("bootimg-over-bootinfo", "bootinfo", version),
        bootimg_over("bootimg-over-tables", "tables", version),
        kpti_scenario(
            "kpti-on",
            &["test-kpti-on"],
            &[],
            // Avec PCID sous KVM (`pcid, forced`) ; le modèle `max` de QEMU
            // sans KVM n'annonce pas PCID (`no pcid, forced`).
            "cpu: kpti on (",
            version,
        ),
        kpti_scenario(
            "kpti-nopcid",
            &["test-kpti-on"],
            &["pcid=off"],
            "cpu: kpti on (no pcid, forced)",
            version,
        ),
        kpti_scenario(
            "kpti-off",
            &["test-kpti-off"],
            &[],
            "cpu: kpti off (forced)",
            version,
        ),
        supervisor_fault_scenario(
            "smep",
            "le noyau appelle une page exécutable du processus d'init : SMEP la refuse, faute décrite",
            &["selftest-smep"],
            "smep: calling 0x",
            "(protection violation, instruction fetch, supervisor)",
            "smep: NOT ENFORCED",
        ),
        supervisor_fault_scenario(
            "smap",
            "le noyau lit une page du processus d'init hors d'usercopy : SMAP la refuse, faute décrite",
            &["selftest-smap"],
            "smap: reading 0x",
            "(protection violation, read, supervisor)",
            "smap: NOT ENFORCED",
        ),
        supervisor_fault_scenario(
            "exec-alias",
            "le noyau écrit par la projection physique dans une trame du texte d'init : alias en lecture seule, faute décrite",
            &["selftest-exec-alias"],
            "exec-alias: writing 0x",
            "(protection violation, write, supervisor)",
            "exec-alias: STILL WRITABLE",
        ),
        supervisor_fault_scenario(
            "seal-alias",
            "le noyau écrit par la projection physique dans une trame d'une mémoire anonyme scellée : alias en lecture seule, faute décrite",
            &["selftest-seal-alias"],
            "seal-alias: writing 0x",
            "(protection violation, write, supervisor)",
            "seal-alias: STILL WRITABLE",
        ),
        Scenario {
            name: "acpi-reserved",
            purpose: "tables ACPI hors de la projection physique (régions ACPI données pour réservées) : lues par la fenêtre temporaire du noyau",
            kernel_features: &[],
            boot_features: &["selftest-acpi-reserved"],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(TRAPS_OK),
                contains(APIC_X2APIC),
                contains(TIMER_OK),
                contains(ACPI_COPY_LINE),
                contains(DMESG_READABLE),
                contains(ACPI_RO_LINE),
                contains(DMESG_RO_LINE),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            // Aucune table sautée ni panique de l'ACPI : la copie d'`init`
            // passe aussi par la fenêtre.
            forbids: vec![ACPI_SKIPPED, "acpi: table window"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "acpi-skip",
            purpose: "une table ACPI dans la mémoire distribuable (la MCFG, simulée) est sautée et dite, absente de la copie d'init, sans panique",
            kernel_features: &["selftest-acpi-skip"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(" skipped (in usable memory)"),
                contains(ACPI_COPY_LINE),
                contains(DMESG_READABLE),
                contains(ACPI_RO_LINE),
                contains(DMESG_RO_LINE),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec!["FAILED", "more tables skipped"],
            input: vec![],
            max_count: &[(ACPI_SKIPPED, 1)],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "acpi-usable",
            purpose: "une table ACPI que le noyau garde (la MADT, simulée) dans la mémoire distribuable : refusée par une panique qui donne son adresse, avant que l'allocateur de trames ne puisse la distribuer",
            kernel_features: &["selftest-acpi-usable"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(TRAPS_OK),
                Expect::AllOf(vec![
                    "panic: acpi: table at 0x".to_string(),
                    " lies in usable memory".to_string(),
                ]),
            ],
            exit_code: Some(EXIT_FAILURE),
            forbids_before_input: &[],
            forbids: vec!["FAILED", "apic: ", "init:"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "tick-wall",
            purpose: "200 battements de la minuterie durent 2 s à l'horloge de l'hôte (base de temps juste, pas seulement cohérente avec le TSC)",
            kernel_features: &["selftest-tick-wall"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                TSC_LINE,
                contains(APIC_X2APIC),
                contains(TIMER_OK),
                contains(TICK_WALL_START),
                contains(&tick_wall_end()),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec![],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            // Bornes asymétriques comme les écarts : un battement perdu ou
            // une ligne lue en retard par l'hôte n'allongent l'intervalle
            // que d'une fraction ; une base de temps fausse d'un facteur
            // 1,5 (ou d'un quart en trop vite) en sort.
            screen: None,
            wall: Some(WallCheck {
                from: TICK_WALL_START,
                to: tick_wall_end(),
                min: TICK_WALL_EXPECTED * 4 / 5,
                max: TICK_WALL_EXPECTED * 3 / 2,
            }),
        },
        budget_scenario("budget", &["selftest-budget"], KPTI_LINE),
        budget_scenario(
            "budget-kpti",
            &["selftest-budget", "test-kpti-on"],
            "cpu: kpti on (",
        ),
        nmi_scenario("nmi-user", &["selftest-nmi"], KPTI_LINE),
        nmi_scenario(
            "nmi-user-kpti",
            &["selftest-nmi", "test-kpti-on"],
            "cpu: kpti on (",
        ),
        Scenario {
            cpu_flags: CLASSIC_MITIGATIONS,
            smp: "",
            machine: "",
            devices: &[],
            ..nmi_scenario("nmi-user-ibrs", &["selftest-nmi"], KPTI_LINE)
        },
        Scenario {
            name: "irq-storm",
            purpose: "tempête d'interruptions : 10 000 déclenchements sans attendre l'acquittement, au plus un signal par acquittement, aucun perdu ; vecteurs étrangers comptés ; ligne coincée étranglée, le pilote fautif tué pendant la tempête",
            kernel_features: &["selftest-irq-storm"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(KPTI_LINE),
                contains(INIT_HELLO),
                IRQ_STORM_LINE,
                contains(IRQ_ACK_LINE),
                contains(IRQ_FOREIGN_LINE),
                IRQ_STUCK_LINE,
                IRQ_KILLED_LINE,
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec!["FAILED"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "screen-panic",
            purpose: "panique avant la lecture du contrat de démarrage : l'écran, ouvert dès l'entrée du noyau, porte la bannière, les traces précoces puis la panique en couleur d'alerte (capture relue avec la police du noyau)",
            kernel_features: &["selftest-panic", "selftest-panic-hold"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains("screen: "),
                contains(START_CPU),
                contains("panic: selftest"),
                contains(PANIC_HOLD),
            ],
            exit_code: Some(EXIT_FAILURE),
            forbids_before_input: &[],
            forbids: vec!["FAILED", "screen: none", START_CONTRACT],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: Some(PANIC_SCREEN),
            wall: None,
        },
        Scenario {
            name: "screen-panic-late",
            purpose: "panique pendant qu'un service tient l'écran (projeté par la sonde framebuffer-rw) : le noyau le reprend, le repeint de tout ce qui a été dit et y écrit la panique en couleur d'alerte",
            kernel_features: &["selftest-panic-after-init", "selftest-panic-hold"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(SCREEN_HANDED),
                contains("panic: selftest after init"),
                contains(PANIC_HOLD),
            ],
            exit_code: Some(EXIT_FAILURE),
            forbids_before_input: &[],
            forbids: vec!["FAILED", "screen: none"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: Some(PANIC_SCREEN),
            wall: None,
        },
        Scenario {
            name: "bad-pixel-format",
            purpose: "code de format de points inconnu dans le contrat de démarrage : l'écran est refusé à l'ouverture précoce (raison au journal), le contrat avant toute référence à la structure, et la panique ouvre quand même l'écran pour s'y écrire",
            kernel_features: &["selftest-bad-pixel-format", "selftest-panic-hold"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains("screen: none (Refused(Format))"),
                contains(START_CONTRACT),
                contains("panic: invalid boot info: bad pixel format"),
                contains(PANIC_HOLD),
            ],
            exit_code: Some(EXIT_FAILURE),
            forbids_before_input: &[],
            forbids: vec!["FAILED", "memory:"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: Some(PANIC_SCREEN),
            wall: None,
        },
        Scenario {
            name: "no-framebuffer",
            purpose: "chargeur sans tampon d'écran : le noyau le dit, n'ouvre aucun écran, laisse l'indice 4 vide et démarre jusqu'au bout",
            kernel_features: &["selftest-no-framebuffer"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains("screen: none (Refused(NoFramebuffer))"),
                contains("framebuffer: none (no framebuffer)"),
                contains("framebuffer-rw: none"),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec!["panic:", "FAILED", SCREEN_HANDED],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "early-trace",
            purpose: "noyau bavard dès son entrée : bannière, écran ouvert et journal préservé cherché avant tout le reste, puis une trace écrite avant chaque étape précoce (moitié basse, processeur, contrat de démarrage), dans cet ordre",
            kernel_features: &[],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(&format!("silex {version}")),
                Expect::AllOf(vec!["screen: ".to_string(), "(buffer at 0x".to_string()]),
                contains("dmesg: "),
                contains(START_LOWER_HALF),
                contains(START_CPU),
                contains(START_CONTRACT),
                contains("paging: lower half unmapped"),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec!["panic:", "FAILED", "screen: none"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "handoff-marks",
            purpose: "jalons du passage de relais : le chargeur a projeté le tampon d'image dans les tables du noyau et y a peint ses cinq pavés, le noyau peint les deux siens par cette fenêtre dès son entrée, avant d'avoir projeté quoi que ce soit, puis relit les sept à l'écran",
            kernel_features: &[],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(&format!("silex {version}")),
                contains("start: handoff marks: 7 of 7 visible"),
                Expect::AllOf(vec!["screen: ".to_string(), "(buffer at 0x".to_string()]),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec!["panic:", "FAILED", "screen: none"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "screen-high",
            purpose: "tampon d'image annoncé à 256 Gio, au-dessus de toute la mémoire vive, comme celui d'un processeur graphique intégré (QEMU n'y a rien : les points se perdent) : le noyau projette l'écran à cette adresse, ne faute pas, démarre jusqu'à init et y dessine sa première ligne ; aucun jalon n'est relu",
            kernel_features: &[],
            boot_features: &["selftest-high-framebuffer"],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains("start: handoff marks: 0 of 7 visible"),
                Expect::AllOf(vec![
                    "screen: ".to_string(),
                    "(buffer at 0x4000000000)".to_string(),
                ]),
                contains("paging: lower half unmapped"),
                contains("user: init entered"),
                // 0.7.13 : le noyau dessine aussi les lignes d'`init`, à
                // cette adresse où chaque point écrit sort de la machine
                // virtuelle. Les sondes chronométrées n'y tiennent plus
                // leur délai : le scénario s'arrête à la première ligne
                // d'`init`, écrite et dessinée sans faute.
                contains("init: started"),
            ],
            exit_code: None,
            forbids_before_input: &[],
            forbids: vec!["panic:", "screen: none"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "screen-reserved",
            purpose: "tampon d'image rangé par le micrologiciel dans de la mémoire qu'il réserve (`FirmwareReserved`, le tampon, seize pages avant lui et seize pages après), comme la mémoire prise par un processeur graphique intégré sur du matériel réel : la capacité du tampon d'écran est posée pour init, exactement sur la plage du tampon, les pages qui le précèdent et le suivent restent refusées à la racine des périphériques, et le démarrage va au bout",
            kernel_features: &[],
            boot_features: &["selftest-reserved-framebuffer"],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(&format!("silex {version}")),
                Expect::AllOf(vec![
                    "devices: screen 0x".to_string(),
                    " derivable inside reserved firmware memory".to_string(),
                ]),
                Expect::AllOf(vec!["framebuffer: ".to_string(), " at index 4".to_string()]),
                Expect::AllOf(vec![
                    "devices: MCFG ECAM 0x".to_string(),
                    " derivable".to_string(),
                ]),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec![
                "panic:",
                "FAILED",
                "screen: none",
                "framebuffer: none",
                "framebuffer-rw: none",
            ],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "display-regions",
            purpose: "zones réservées de la fonction d'affichage (0.23.0, demande K5) : noyau compilé avec selftest-display-regions, une fonction d'affichage simulée désigne une OpRegion à 0x18 octets dans la première région ACPI NVS et une mémoire volée au début de la première région de mémoire réservée hors ECAM ; chaque plage est jugée contre la carte, percée exactement dans les exclusions de la racine des périphériques, dérivée par l'autotest (première et dernière page), et les pages voisines restent refusées",
            kernel_features: &["selftest-display-regions"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(&format!("silex {version}")),
                Expect::AllOf(vec![
                    "devices: display OpRegion 0x".to_string(),
                    " derivable".to_string(),
                ]),
                Expect::AllOf(vec![
                    "devices: display stolen memory 0x".to_string(),
                    " derivable".to_string(),
                ]),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec!["panic:", "FAILED", "refused (", "no display function"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "screen-fault",
            purpose: "tampon d'écran dont la première écriture faute (fenêtre projetée en lecture seule) : la faute est décrite par une panique écrite au journal avant de toucher l'écran, la seconde faute, pendant le dessin de la panique, fait abandonner l'écran, et le noyau s'arrête au lieu de se figer",
            kernel_features: &["selftest-screen-fault"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                Expect::AllOf(vec!["panic: ".to_string(), "page fault".to_string()]),
                contains(SCREEN_GIVEN_UP),
                Expect::AllOf(vec!["panic: ".to_string(), "page fault".to_string()]),
            ],
            exit_code: Some(EXIT_FAILURE),
            forbids_before_input: &[],
            forbids: vec!["FAILED", "memory:", START_LOWER_HALF],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "tick-stolen",
            purpose: "hôte chargé (noyau de test qui se prive du processeur 9 ms sur 12 pendant le contrôle des battements, interruptions masquées) : toutes les fenêtres perdent des battements, mais deux battements se suivent à leur rythme ; le noyau le dit et démarre au lieu de paniquer sur une minuterie lente",
            kernel_features: &["selftest-tick-stolen"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains("apic: "),
                contains(TICKS_LOST),
                contains(CAPS_OK),
                contains(ALL_PASSED),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec!["FAILED", "panic:", "Hz took"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "no-tick",
            purpose: "minuterie de l'APIC local muette (entrée masquée par le noyau de test) : l'attente des battements du contrôle de démarrage est bornée par le TSC et finit en panique lisible au bout d'une seconde, au lieu de figer le noyau dans hlt",
            kernel_features: &["selftest-no-tick"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![contains("apic: "), contains(NO_TICK)],
            exit_code: Some(EXIT_FAILURE),
            forbids_before_input: &[],
            forbids: vec!["FAILED", "ticks at", "caps: ok"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "diag-panic",
            purpose: "démarrage de diagnostic : après une panique le journal préservé la porte, puis la machine redémarre à chaud aussitôt",
            kernel_features: &["selftest-diagnostic", "selftest-dmesg-panic"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(DIAGNOSTIC_ON),
                contains(DMESG_PRESERVED),
                contains("panic: dmesg-test: deliberate panic"),
                contains(DMESG_PANIC_KEPT),
                contains(DIAGNOSTIC_PANIC),
            ],
            // Réinitialisation de la machine : QEMU, lancé avec
            // `-no-reboot`, finit en code 0.
            exit_code: Some(EXIT_RESET),
            forbids_before_input: &[],
            forbids: vec!["FAILED", DIAGNOSTIC_STUCK, "caps: ok"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "diag-panic-early",
            purpose: "démarrage de diagnostic : une panique avant la lecture du contrat de démarrage le lit brut et redémarre à chaud",
            kernel_features: &["selftest-diagnostic", "selftest-panic"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![contains("panic: selftest"), contains(DIAGNOSTIC_PANIC)],
            // Réinitialisation de la machine : QEMU, lancé avec
            // `-no-reboot`, finit en code 0.
            exit_code: Some(EXIT_RESET),
            forbids_before_input: &[],
            forbids: vec!["FAILED", DIAGNOSTIC_STUCK, DIAGNOSTIC_ON, "memory:"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "diag-rest",
            purpose: "démarrage de diagnostic : dix secondes après le repos, à l'horloge de l'hôte, la machine redémarre à chaud",
            kernel_features: &["selftest-diagnostic"],
            boot_features: &[],
            kernel_image: KernelImage::Dist,
            expects: vec![
                contains(DIAGNOSTIC_ON),
                contains(KERNEL_IDLE),
                contains(DIAGNOSTIC_REST),
            ],
            // Réinitialisation de la machine : QEMU, lancé avec
            // `-no-reboot`, finit en code 0.
            exit_code: Some(EXIT_RESET),
            forbids_before_input: &[],
            forbids: vec![INIT_EXITED, "panic:", "FAILED", DIAGNOSTIC_STUCK],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: Some(WallCheck {
                from: KERNEL_IDLE,
                to: DIAGNOSTIC_REST.to_string(),
                min: Duration::from_millis(9_500),
                max: Duration::from_secs(25),
            }),
        },
        Scenario {
            name: "dmesg",
            purpose: "journal du noyau : copié dans une région préservée puis tenu à jour ligne par ligne, relu comme le chargeur le relira (sommes et bornes), de la bannière à la dernière ligne",
            kernel_features: &["selftest-dmesg"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(HEAP_OK),
                contains(DMESG_PRESERVED),
                DMESG_READ_BACK,
                contains(CAPS_OK),
                contains("init: all checks passed"),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec!["panic:", "FAILED", "dmesg: not preserved"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "dmesg-panic",
            purpose: "panique dans le journal : après une panique voulue, la région préservée porte le drapeau de panique, le message et son emplacement, relue comme le chargeur la relira",
            kernel_features: &["selftest-dmesg-panic"],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(DMESG_PRESERVED),
                DMESG_READ_BACK,
                contains("panic: dmesg-test: deliberate panic"),
                contains(DMESG_PANIC_KEPT),
            ],
            exit_code: Some(EXIT_FAILURE),
            forbids_before_input: &[],
            forbids: vec!["FAILED", "dmesg: not preserved", "caps: ok"],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        bench_scenario("bench", &["bench"], KPTI_LINE),
        bench_scenario("bench-kpti", &["bench", "test-kpti-on"], "cpu: kpti on ("),
        bench_scenario(
            "bench-flat",
            &["bench", "test-kpti-off"],
            "cpu: kpti off (forced)",
        ),
        ipc_bench_scenario("ipc-bench", false),
        ipc_bench_scenario("ipc-bench-kpti", true),
        Scenario {
            purpose: "régression injectée de ×1,5 (démarrage, changement d'espace) : les bornes de bench doivent la refuser",
            ..bench_scenario(REGRESSION_SCENARIO, &["bench-regression"], KPTI_LINE)
        },
        bench_trace_scenario("bench-trace", &["bench-trace"], KPTI_LINE),
        bench_trace_scenario(
            "bench-trace-kpti",
            &["bench-trace", "test-kpti-on"],
            "cpu: kpti on (",
        ),
        budget_scenario(
            "budget-flat",
            &["selftest-budget", "test-kpti-off"],
            "cpu: kpti off (forced)",
        ),
        Scenario {
            name: "big-memory",
            purpose: "8 Gio de mémoire : métadonnées de l'allocateur de trames et projection physique à cette taille",
            kernel_features: &[],
            boot_features: &[],
            kernel_image: KernelImage::Built,
            expects: vec![
                contains(&format!("silex {version}")),
                Expect::UsableMib {
                    min: u64::from(BIG_MEMORY_MIN_USABLE_MIB),
                    max: u64::from(BIG_MEMORY_MIB),
                },
                contains("paging: lower half unmapped"),
                Expect::AtLeast {
                    text: ALIASES_CHECKED,
                    min: MIN_ALIAS_PAGES,
                },
                contains(NON_RAM_UNMAPPED),
                contains(USABLE_MAPPED),
                contains(BOOTIMG_LINE),
                contains(TIME_LINE),
                Expect::Frames {
                    min: BIG_MEMORY_MIN_FRAMES,
                    max: frames_of(BIG_MEMORY_MIB),
                },
                contains(DMA_LINE),
                contains(HEAP_OK),
                contains(TRAPS_OK),
                TSC_LINE,
                contains(APIC_X2APIC),
                contains(TIMER_OK),
                ECAM_DERIVABLE,
                contains(CAPS_OK),
                CPU_LINE,
                contains(KPTI_LINE),
                contains(SPEC_LINE),
                contains(ENTRY_OK),
                contains(INIT_ENTERED),
                contains(INIT_HELLO),
                contains("vm: 4096 MiB mapped, first and last page touched"),
                contains(ALL_PASSED),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec![
                MENU_TITLE,
                DEVICES_NONE,
                "memory: map truncated",
                UNMAPPED_RESERVED,
            ],
            input: vec![],
            max_count: &[],
            memory_mib: BIG_MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "dist-boot",
            purpose: "l'ESP de cargo xtask dist (noyau sans appel de développement, service status) démarre et finit au repos, sans échec",
            kernel_features: &[],
            boot_features: &[],
            kernel_image: KernelImage::Dist,
            expects: vec![
                contains(&format!("silex {version}")),
                contains(KERNEL_SHIPPED),
                contains(DMESG_READABLE),
                contains(CAPS_OK),
                contains(ENTRY_OK),
                contains(INIT_ENTERED),
                // 0.7.13 : sans appel de développement, `init` parle par
                // son journal de service.
                contains("init: started"),
                contains(SCREEN_HANDED),
                contains(KERNEL_IDLE),
                contains(SCREEN_CAPTURED),
            ],
            // Jamais fini : QEMU est tué `GRACE` après le repos annoncé et
            // la capture de l'écran, et rien ne doit suivre (`init` qui
            // sortirait de son attente).
            exit_code: None,
            forbids_before_input: &[],
            // « diagnostic: » : sans le bit du contrat, jamais de
            // redémarrage automatique ni d'annonce.
            forbids: vec![
                KERNEL_DEVELOPMENT,
                TEST_KERNEL_LINE,
                INIT_EXITED,
                "panic:",
                "FAILED",
                "init: check",
                "diagnostic:",
            ],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            // L'écran porte les lignes du noyau et d'`init` jusqu'à ce que
            // `status` le projette (0.7.13), puis la ligne d'état.
            screen: Some(ScreenCheck {
                after: KERNEL_IDLE,
                kind: ScreenKind::BootThenStatus(DIST_STATUS),
                release: "",
            }),
            wall: None,
        },
        Scenario {
            name: "services",
            purpose: "la suite de démarrage de la conception (6.1) : init lance pong et ping d'après le manifeste, ping appelle, pong répond puis plante (écriture dans ses relocalisations remises en lecture seule), init le relance sans recâbler et le deuxième appel de ping aboutit par la même poignée ; pong relancé répond puis sort avec le code 7, init le relance encore et le troisième appel aboutit ; pong sort alors avec le code définitif 3, init ne le relance pas et ferme son Endpoint, et le quatrième appel de ping finit en PeerClosed",
            kernel_features: &[],
            boot_features: &[],
            kernel_image: KernelImage::Services,
            expects: vec![
                contains(INIT_ENTERED),
                contains("init: started"),
                contains(START_CAPS_IMAGE_KEPT),
                contains(PING_TLS_LINE),
                contains("ping: sending 1"),
                contains("pong: received 1, replying 2"),
                contains("ping: received 2"),
                Expect::EndsWith {
                    texts: vec![PONG_CRASHED.to_string()],
                    end: ", restarting".to_string(),
                },
                contains("pong: started (restart 1)"),
                contains("pong: received 3, replying 4"),
                contains(PONG_EXITED),
                contains("pong: started (restart 2)"),
                contains("pong: received 5, replying 6"),
                contains(PONG_DEFINITIVE),
                contains(START_CAPS_IMAGE_CLOSED),
                contains("ping: peer closed"),
                contains(ALL_PASSED),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec!["panic:", "FAILED", GIVING_UP, "init: check", "not started"],
            input: vec![],
            max_count: &[(PONG_CRASHED, 1), (PONG_EXITED, 1)],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "restart-limit",
            purpose: "pong plante à chaque démarrage : trois relances (restart = 3/30s), puis init abandonne et ferme son Endpoint, et l'appel de ping finit en PeerClosed au lieu d'attendre toujours",
            kernel_features: &[],
            boot_features: &[],
            kernel_image: KernelImage::RestartLimit,
            expects: vec![
                contains(INIT_ENTERED),
                contains("init: started"),
                contains(START_CAPS_IMAGE_KEPT),
                Expect::EndsWith {
                    texts: vec![PONG_CRASHED.to_string()],
                    end: ", restarting".to_string(),
                },
                contains("pong: started (restart 3)"),
                contains("init: pong failed, giving up"),
                contains(START_CAPS_IMAGE_CLOSED),
                contains("ping: peer closed"),
                contains(ALL_PASSED),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec![
                "panic:",
                "FAILED",
                "pong: received",
                "pong: started (restart 4)",
                "init: check",
                "not started",
            ],
            input: vec![],
            max_count: &[(PONG_CRASHED, 3), (GIVING_UP, 1)],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        Scenario {
            name: "start-failed",
            purpose: "le quota de pong excède les ressources de la machine, init ferme son point de réception et ping reçoit PeerClosed",
            kernel_features: &[],
            boot_features: &[],
            kernel_image: KernelImage::StartFailed,
            expects: vec![
                contains(INIT_ENTERED),
                contains("init: pong not started (process)"),
                contains(START_CAPS_NONE_KEPT),
                contains("ping: peer closed"),
                contains(ALL_PASSED),
            ],
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec![
                "panic:",
                "FAILED",
                "init: check",
                "pong: started",
                "restarting",
            ],
            input: vec![],
            max_count: &[("not started", 1)],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
        driver_scenario(
            "supervisor-death",
            "après une faute puis une sortie du superviseur, sa nouvelle instance reprend l'IRQ 12 du descendant qui calculait sans fin",
            KernelImage::SupervisorDeath,
            &[
                "init: kept 2 start capabilities, closed 8",
                "supervisor: driver running with IRQ 12",
                PONG_CRASHED,
                "supervisor: IRQ 12 recovered after fault",
                "supervisor: driver running with IRQ 12",
                PONG_EXITED,
                "supervisor: IRQ 12 recovered after exit",
                PONG_DEFINITIVE,
                "init: kept 0 start capabilities, closed 2",
                "ping: peer closed",
            ],
        ),
        driver_scenario(
            "ioports",
            "le service lit et écrit les deux ports du clavier, sans atteindre COM1 ni élargir sa plage, et mesure une attente de 1 ms",
            KernelImage::IoPorts,
            &[
                "init: reserved not started (I/O ports)",
                START_CAPS_NONE_KEPT,
                "ioports: 60/64 read and write, bounds and rights checked",
                "ioports: 1 ms delay, best ",
            ],
        ),
        irq_line_scenario(
            "irq-line",
            "IRQ 1 sur front jamais masquée : un front reçu avant l'acquittement est retenu par la porte puis signalé une fois, aucun n'est perdu ; broches 1 et 12 exclusives puis réutilisables",
            &[],
            IRQ_LINE_HELD,
            IRQ_LINE_MASKED,
            IRQ_LINE_LATE_SILENT,
            "",
        ),
        remapped(irq_line_scenario(
            "irq-line-remapped",
            "comme irq-line, interruptions remappées par l'IOMMU de QEMU (0.21.0) : la broche désigne l'entrée de son vecteur dans la table du noyau, le format compatible est refusé",
            &[],
            IRQ_LINE_HELD,
            IRQ_LINE_MASKED,
            IRQ_LINE_LATE_SILENT,
            "",
        )),
        remapped(irq_line_scenario(
            "irq-line-level-remapped",
            "comme irq-line-level, interruptions remappées (0.21.0) : l'entrée d'une ligne de niveau est déclenchée par niveau, la fin d'interruption atteint l'IOAPIC et la ligne repart",
            &["selftest-isa-level"],
            IRQ_LINE_MASKED,
            IRQ_LINE_HELD,
            IRQ_LINE_LATE_SIGNALLED,
            "",
        )),
        irq_line_scenario(
            "irq-line-smp4",
            "comme irq-line sur 4 processeurs : le front retenu étrangle le vecteur sur le cœur 0, les battements des autres cœurs ne lèvent pas cet étranglement à sa place, et la touche suivante est reçue",
            &[],
            IRQ_LINE_HELD,
            IRQ_LINE_MASKED,
            IRQ_LINE_LATE_SILENT,
            "4",
        ),
        irq_line_scenario(
            "irq-line-level",
            "noyau de test qui programme les lignes ISA sur niveau : IRQ 1 masquée de chaque livraison à son acquittement, rien ne passe entre les deux",
            &["selftest-isa-level"],
            IRQ_LINE_MASKED,
            IRQ_LINE_HELD,
            IRQ_LINE_LATE_SIGNALLED,
            "",
        ),
        Scenario {
            input: vec![Input::on("keyboard: ready", "\x01csendkey x 150\r\x01c")],
            forbids_before_input: &[("keyboard: x pressed", 0)],
            ..driver_scenario(
                "keyboard-probe",
                "un pilote sans racine reçoit les codes d'appui et de relâchement de la touche x sur deux notifications",
                KernelImage::KeyboardProbe,
                &[
                    START_CAPS_NONE_KEPT,
                    "keyboard: ready",
                    "keyboard: x pressed 2d released ad",
                ],
            )
        },
        Scenario {
            devices: &["virtio-rng-pci,disable-legacy=on"],
            ..driver_scenario(
                "virtio-probe",
                "un service pilote un périphérique virtio réel sans rien d'autre que ses capacités : MCFG lue dans la copie des tables, fonction trouvée dans la fenêtre ECAM, registres d'un BAR projetés, file en mémoire DMA, interruption MSI-X reçue par notification",
                KernelImage::VirtioProbe,
                &[
                    START_CAPS_NONE_KEPT,
                    "virtio: rng found at 00:",
                    "virtio: queue of 8 ready, msi-x bound",
                    "virtio: 64 random bytes received on an interrupt",
                ],
            )
        },
        kernel_line_first(
            IOMMU_ON,
            kernel_line_first(
                IOMMU_REMAPPED,
                Scenario {
                    devices: IOMMU_DEVICES,
                    machine: "kernel-irqchip=split",
                    // Les deux messages forgés ; le vecteur rendu, dont la
                    // carte garde le message, n'écrit rien (0.36.0).
                    max_count: &[("iommu: blocked interrupt by", 2)],
                    ..driver_scenario(
                        "iommu",
                        "IOMMU Intel (VT-d) sous QEMU : le noyau lit la DMAR et active la traduction ; un pilote d'essai attache une page de l'arène au périphérique edu, qui y copie ; son écriture hors de la page est refusée et journalisée, il continue de copier, puis sa page fermée lui est retirée",
                        KernelImage::IommuEdu,
                        &[
                            "edu: the kernel says its DMA is confined",
                            // 0.36.0 (audit, D-2).
                            "edu: never attached, its write into the arena blocked",
                            "edu: found at 00:",
                            "edu: 64 bytes copied into its window and back",
                            "iommu: blocked write by 00:",
                            "edu: write outside its window blocked, memory unchanged",
                            "edu: still copying into its window after that",
                            // 0.33.0 (audit B3) : la dernière page sortie,
                            // les tables du domaine sont rendues.
                            IOMMU_RELEASED,
                            "edu: write into its closed window blocked",
                            DMA_BLOCK_COPIED,
                            DMA_BLOCK_REFUSED,
                            "edu: MSI delivered through the remapping table",
                            "iommu: blocked interrupt by 00:03.0 (entry 250, reason 0x22)",
                            "iommu: blocked interrupt by 00:03.0 (entry 300, reason 0x21)",
                            "edu: forged MSIs refused, entry 250 absent and entry 300 beyond the table",
                            "edu: MSI still delivered after that",
                            // 0.36.0 (audit, C1).
                            "edu: a flooded vector holds no other back",
                            "edu: a vector given back no longer interrupts",
                            &directed_line(1),
                            PIN_TAKEN,
                            "iommu: blocked write by 00:03.0",
                            PIN_READ_BACK,
                            "edu: write into a read-only pinned page blocked",
                            "iommu: blocked read by 00:03.0",
                            "edu: a page of a closed pin no longer read",
                        ],
                    )
                },
            ),
        ),
        // 0.40.0 (D-ESSAI-IOMMU) : deux `edu`, dont un à la place de la
        // carte graphique, sans plage réservée déclarée.
        kernel_line_first(
            IOMMU_ON,
            kernel_line_first(
                "iommu: display 00:02.0 keeps reading 0x",
                Scenario {
                    kernel_features: &["selftest-display-regions"],
                    devices: &[
                        "intel-iommu,intremap=on",
                        "edu,addr=02.0,dma_mask=0xffffffffffffffff",
                        "edu,addr=03.0,dma_mask=0xffffffffffffffff",
                    ],
                    machine: "kernel-irqchip=split",
                    max_count: &[("iommu: blocked ", 7)],
                    ..driver_scenario(
                        "iommu-inherited-screen",
                        "l'image du micrologiciel sous l'IOMMU (0.40.0) : noyau compilé avec selftest-display-regions, edu à la place de la carte graphique intégrée, aucune plage réservée déclarée ; il lit la mémoire volée simulée avant toute attache, une fois attaché et une fois sa mémoire rendue, n'y écrit dans aucun de ces états, ne lit pas les pages qui la bordent, et l'edu voisin ne la lit pas",
                        KernelImage::IommuEdu,
                        &[
                            "iommu: blocked write by 00:02.0",
                            "iommu: blocked read by 00:02.0",
                            "iommu: blocked read by 00:02.0",
                            "edu: pages around the stolen memory tried",
                            "edu: firmware image read before any attach, not written",
                            "iommu: blocked write by 00:02.0",
                            "edu: firmware image still read once attached, not written",
                            "iommu: domain of 00:02.0 released",
                            "iommu: blocked write by 00:02.0",
                            "edu: firmware image still read after its driver, not written",
                            "iommu: blocked read by 00:03.0",
                            "iommu: blocked read by 00:03.0",
                            "edu: firmware image hidden from another card, attached or not",
                        ],
                    )
                },
            ),
        ),
        kernel_line_first(
            IOMMU_NONE,
            Scenario {
                devices: &[EDU_DEVICE],
                ..driver_scenario(
                    "iommu-none",
                    "sans IOMMU, rien ne change et le journal le dit : memory_attach réussit sans effet, l'écriture du périphérique edu hors de sa page arrive en mémoire",
                    KernelImage::IommuEdu,
                    &[
                        "edu: the kernel says its DMA is not confined",
                        "edu: never attached, its write into the arena landed, DMA not confined",
                        "edu: found at 00:",
                        "edu: 64 bytes copied into its window and back",
                        "edu: write outside its window landed, DMA not confined",
                        "edu: write into its closed window landed, DMA not confined",
                        DMA_BLOCK_COPIED,
                        DMA_BLOCK_REFUSED,
                        "edu: MSI delivered in compatibility format, interrupts not remapped",
                        // 0.36.0 (audit, A-4).
                        "traps: unexplained NMI ignored (1 so far)",
                        "edu: a forged NMI message did not stop the kernel",
                        &directed_line(1),
                        PIN_TAKEN,
                        PIN_READ_BACK,
                        "edu: write into a read-only pinned page landed, DMA not confined",
                    ],
                )
            },
        ),
        driver_scenario(
            "wall-clock",
            "heure murale (0.20.0, demande K4) : l'heure lue au démarrage par le chargeur (RTC) est publiée dans la page de l'horloge ; le service qui tient la capacité clock la règle au 1er janvier 2030 ; une application sans aucune capacité voit 2030 par la page et par clock_now(1), et clock_set lui est refusé",
            KernelImage::WallClock,
            &[
                "clock-set: boot wall time read from the RTC, page and call agree",
                "clock-set: wall time set to 2030-01-01T00:00:00Z",
                "clock-read: 2030 seen without a capability, from the page and from clock_now(1)",
                "clock-read: clock_set refused without the capability",
            ],
        ),
        driver_scenario(
            "image-outside",
            "une image assemblée comme le ferait un autre dépôt démarre : un programme copié hors de l'espace de travail, compilé seul avec les drapeaux de basalte-image, rangé avec init par la commande image, lancé d'après son manifeste",
            KernelImage::Outside,
            &["outside: started from an image composed out of the tree"],
        ),
        driver_scenario(
            "heap-probe",
            "le tas d'un processus (basalte-sys, fonctionnalité alloc) : rien de pris avant la première allocation, croissance par tranches de 2 Mio, 17 Mio d'un seul tenant, refus par la borne déclarée sans rien prendre, refus par le compte sans casser le tas, bloc rendu réemployé, deux fils sur le même tas",
            KernelImage::HeapProbe,
            &[
                "heap: first block in the region, 2 MiB reserved of 64 declared",
                "heap: 17 MiB in one block, written, 18 MiB reserved",
                "heap: refused beyond the declared bound, nothing reserved",
                "heap: 24 MiB refused by the quota at ",
                "heap: freed block reused, nothing more reserved",
                "heap: two threads, 1200000 rounds each, no block given twice",
            ],
        ),
        driver_scenario(
            "heap-tight",
            "le vrai tas d'un pilote à petite borne (2 Mio, relecture de f7c47dc) : un fil seul qui alloue à une profondeur de pile et rend à une autre ne découpe pas plus que ce que gardent trois caches pleins de blocs de 2 Kio, et un bloc de 1,5 Mio tient encore (M-A, m1) ; à quatre profondeurs voisines dans trois régions éloignées, le surplus mesuré reste sous la limite écrite, 16 pages par tranche de 16 Kio de pile plus 4 (m2 : rouge sur f7c47dc, où chaque profondeur a son cache) ; trois fils qui allouent ensemble jusqu'au refus vident les caches des autres, chaque refus jugé (au refus d'un fil, les fils tiennent tout ce qu'un fil seul obtient ensuite, à une recharge en cours par autre fil près, m5), autant de blocs à la fin, aucun donné deux fois (m-e) ; coût d'un refus au tas plein dit (m3)",
            KernelImage::HeapTight,
            &[
                "heap-tight: one thread, 8 stack depths, 64 rounds of 48 blocks of 2 KiB: ",
                "heap-tight: 1.5 MiB granted after the small blocks",
                "heap-tight: one thread, three regions of four near depths, blocks of 1 KiB: ",
                "heap-tight: 3 threads to the bound: ",
                "heap-tight: a refusal at the bound: ",
                "heap-tight: the threads held every free block, no block given twice",
            ],
        ),
        heap_scale_alone(driver_scenario(
            "heap-scale",
            "passage à l'échelle du tas d'un processus (0.33.1, défaut mesuré par Pyrite) : quatre fils qui allouent et libèrent ensemble sur le même tas ne vont pas plus de 1,5 fois plus lentement que l'un après l'autre (rapport au plus 150 centièmes, le meilleur de onze mesures, depuis 0.34.0 ; 400 en 0.33.2, 200 jusqu'en 0.33.1), temps de processeur dit, et ensemble au plus deux futex_wake par futex_wait, plus 64 (0.33.2 ; la 0.33.1 réveillait à chaque rendu) ; d'abord, verrou du tas tenu 50 ms, deux fils qui allouent dorment sur son futex sans un thread_yield et finissent après le rendu (appels comptés) ; jusqu'en 0.33.0, l'attente du verrou du tas appelait thread_yield en boucle",
            KernelImage::HeapScale,
            &[
                " futex sleeps, 0 thread_yield calls, ",
                "heap-scale: 4 threads, 400000 turns each, serial ",
                "heap-scale: together at most 1.5 times as slow as serial",
            ],
        )),
        heap_scale_alone(on_cpus(
            driver_scenario(
                "heap-scale-smp4",
                "comme heap-scale sur 4 processeurs : là où l'attente du verrou du tas par appels au noyau coûtait le plus",
                KernelImage::HeapScale,
                &[
                    " futex sleeps, 0 thread_yield calls, ",
                    "heap-scale: 4 threads, 400000 turns each, serial ",
                    // Une seule attente : la ligne n'est écrite qu'après le
                    // rapport, les réveils et la comparaison au tas de 0.29.0.
                    "futex_wake at most twice futex_wait plus 64, not slower than the thread_yield heap",
                ],
            ),
            "4",
        )),
        driver_scenario(
            "start-caps",
            "le bloc de départ liste les capacités d'un service (genre, argument, poignée) : receive en tête quel que soit l'ordre du manifeste, chaque poignée listée est l'objet annoncé et sert, rien n'est donné hors de la liste",
            KernelImage::CapsProbe,
            &[
                "caps: 6 capabilities listed, receive first whatever the manifest order",
                "caps: each listed handle is the capability it is listed as",
                "caps: nothing beyond the list, no handle for an undeclared capability",
                "caps: receive without +tag cannot tag a handle",
            ],
        ),
        on_cpus(
            driver_scenario(
                "abi-fuzz",
                "fuzz de l'ABI (0.28.0) : un service lance des enfants de quatre fils qui appellent le noyau au hasard (numéros connus ou non, poignées plausibles, adresses limites, tailles extrêmes, mots quelconques), sur 4 processeurs ; un enfant fini, fautif ou bloqué (tué au bout de 300 ms) est normal ; le noyau ne panique jamais, chaque enfant tué meurt, tout le quota revient. Graine au journal ; BASALTE_FUZZ_CHILDREN, BASALTE_FUZZ_CALLS et BASALTE_FUZZ_SEED à la construction pour la version longue ou pour rejouer",
                KernelImage::AbiFuzz,
                &["abi-fuzz: seed ", "kernel intact, quota back"],
            ),
            "4",
        ),
        driver_scenario(
            "log-read",
            "relecture du journal du noyau (0.31.0, demande du Terminal de Jaspe) : un service qui déclare log-read tient la racine des journaux avec READ seul (ni création ni écriture) et relit le journal par log_read, curseur tenu par lui : lignes du démarrage et la sienne depuis le curseur 0, lecture vide sans attente au bout, la ligne suivante à partir du curseur, un second curseur indépendant, octets perdus dits après plus de 64 Kio écrits, curseur au-delà de l'écrit refusé ; un service sans log-read ne relit le journal par aucune poignée",
            KernelImage::LogRead,
            &[
                "log-blind: no handle reads the kernel journal",
                "log-reader: READ only, creates and writes nothing",
                "log-reader: boot lines and its own line read from cursor 0, nothing more without waiting",
                "log-reader: each cursor its own, the next line read from the cursor",
                "log-reader: overwritten bytes reported as lost, reading resumes at the oldest kept",
                "log-reader: a cursor beyond the end refused",
            ],
        ),
        stats_scenario("stats", "1"),
        stats_scenario("stats-smp4", "4"),
        call_deadline_scenario("call-deadline", "1"),
        call_deadline_scenario("call-deadline-smp4", "4"),
        deadline_lag_scenario("deadline-lag", "1"),
        deadline_lag_scenario("deadline-lag-smp4", "4"),
        Scenario {
            cpu_flags: &["-arat"],
            ..deadline_scenario(
                "deadline-no-arat",
                "repli sans ARAT (0.39.0, relecture) : le noyau le dit au démarrage, garde la minuterie périodique de 10 ms sur ses quatre cœurs, et le battement sert les échéances",
                "4",
                Some("timer: fine deadlines: no on 4 of 4 cpus (no ARAT: 4,"),
            )
        },
        Scenario {
            cpu_flags: &["-invtsc"],
            ..deadline_scenario(
                "deadline-no-invariant-tsc",
                "repli sans TSC invariant (0.39.0, relecture) : le noyau le dit au démarrage, garde la minuterie périodique de 10 ms sur ses quatre cœurs, et le battement sert les échéances",
                "4",
                Some("timer: fine deadlines: no on 4 of 4 cpus (no ARAT: 0, TSC not invariant: 4,"),
            )
        },
        timer_faults_scenario(),
        deadline_held_scenario(),
        driver_scenario(
            "boot-entry",
            "une entrée de l'image de démarrage (0.29.0, audit de l'assemblage) : un service qui déclare boot-entry:firmware ne reçoit que les pages de cette entrée, en lecture et projection seules, avec sa longueur exacte au bloc de départ ; la table de l'image et l'entrée wifi.conf (un réseau enregistré avec sa phrase de passe d'essai) lui restent hors d'atteinte : projection et dérivation au-delà de la fenêtre, écriture et copie de la poignée refusées, aucune autre poignée",
            KernelImage::BootEntry,
            &[
                "entry-probe: firmware given alone, READ and MAP, its pages only",
                "entry-probe: image table, other entries and the rest of the image out of reach",
            ],
        ),
        driver_scenario(
            "boot-entry-give",
            "une entrée de l'image de démarrage confiée (0.37.0, demande du shell) : un service qui déclare boot-entry:entry-tool+give et boot-entry:firmware lance le premier programme depuis sa fenêtre sans tenir l'image, et le confie à son enfant, qui le relance à son tour en ne donnant que READ et MAP ; firmware, sans +give, ne s'exécute ni ne se confie ; ni l'image ni wifi.conf ne sont à portée",
            KernelImage::BootEntryGive,
            &[
                "entry-giver: +give adds EXECUTE, DUPLICATE and TRANSFER to that entry alone",
                "entry-giver: the entry without +give neither runs nor is given; no WRITE, nothing past the window",
                "entry-giver: neither the image nor wifi.conf within reach",
                "entry-tool: given on with READ and MAP only, neither run nor given again",
                "entry-giver: the entry ran without the image, and its child ran it again",
            ],
        ),
        Scenario {
            expects: vec![
                contains(INIT_ENTERED),
                contains("init: entry-probe not started (boot entry not a program)"),
                contains("init: check entry-probe failed"),
            ],
            exit_code: Some(EXIT_FAILURE),
            forbids: vec!["panic:", "entry-probe: ", ALL_PASSED],
            ..driver_scenario(
                "boot-entry-data",
                "une entrée de données déclarée +give (0.37.0) : la construction refuse ce manifeste ; rangé sans ce contrôle, init le refuse aussi et ne lance pas le service, wifi.conf n'est confié à personne",
                KernelImage::BootEntryData,
                &[],
            )
        },
        Scenario {
            devices: &[
                "memory-backend-ram,id=window,size=256M,share=on",
                "ivshmem-plain,memdev=window",
            ],
            ..driver_scenario(
                "device-window",
                "mémoire de carte de 256 Mio au-dessus de 4 Gio (0.37.0, OB-2 et OB-4 d'Opale) : un pilote dérive de la racine des périphériques la BAR 2 de 64 bits d'ivshmem en un appel, en écriture combinée ; ses 32 dernières pages, redérivées, gardent ce mode, s'écrivent et se relisent par la fenêtre ; rien au-delà ; le temps des écritures sans cache et combinées est dit, pas jugé (KVM ne suit la PAT de l'invité que si l'hôte le demande)",
                KernelImage::DeviceWindow,
                &[
                    "device-window: 256 MiB above 4 GiB derived at once, its last 32 pages written and read back",
                    "device-window: nothing derived past its end, cache mode inherited",
                    "device-window: 128 KiB written in ",
                ],
            )
        },
        driver_scenario(
            "memory-revoke",
            "mémoire partagée reprise (0.38.0, OB-6 d'Opale) : trois processus gardent leur projection d'une mémoire dérivée avec REVOKE et y écrivent sans fin ; après memory_revoke la place est réécrite et confiée à un autre, plus rien n'y est lu ni écrit par eux, chacun meurt d'une faute de page, l'autre vit jusqu'au bout ; 64 reprises de suite ; une reprise en plus de cinquante passes pendant que d'autres projettent, dérivent, copient et envoient la mémoire ; l'auteur tué, tout est repris avant l'annonce de sa fin, et il est relancé sur la même place",
            KernelImage::MemoryRevoke,
            &[
                "revoke-probe: 3 processes writing through a revoked memory: nothing written after the call, each killed by a page fault",
                "revoke-probe: 64 memories of one session revoked in a row",
                "revoke-probe: one memory of 400 projections revoked by steps, while mapped, derived, copied and sent: all refused, nothing left",
                "revoke-probe: author killed, its memory revoked before its end is announced; started again on the same place",
                "revoke-probe: the holder of the memory that took the place lived on, untouched",
            ],
        ),
        driver_scenario(
            "many-caps",
            "32 capacités par service (0.27.0, 8 avant) : un service en déclare seize, les retrouve dans son bloc de départ de version 3, aux poignées 2 à 17, et se sert de chacune par son propre appel (réception, journal, tables ACPI et racine des périphériques, bloc DMA, vecteur et ligne, cinq plages de ports, journal du noyau, image, écran, heure)",
            KernelImage::ManyCaps,
            &[
                "many-caps: 16 capabilities listed, handles 2 to 17",
                "many-caps: each of the 16 capabilities used through its own handle",
            ],
        ),
        {
            let mut s = driver_scenario(
                "clock-page",
                "horloge monotone sans appel au noyau (0.15.0, A24) : le noyau publie l'origine et la conversion du TSC dans une page projetée en lecture seule à la première lecture ; clock-probe la lit par basalte_sys::clock_monotonic, encadrée par deux clock_now à chaque essai, sur quatre fils préemptés qui ne la voient jamais reculer, moins chère que l'appel ; quatre processeurs",
                KernelImage::ClockProbe,
                &[
                    "clock: the page agrees with clock_now over 10000 reads",
                    "clock: 800000 reads on 4 threads, never backwards",
                    "clock: read in ",
                ],
            );
            s.expects.insert(
                0,
                contains(
                    "clock: readable without a system call at 0x7ffffffff000 (invariant TSC: ",
                ),
            );
            s.smp = "4";
            s
        },
        driver_scenario(
            "log-rate",
            "débit de journal accordé par le manifeste (0.14.0, A23) : rate-probe déclare log:rate=8K ; sa rafale vaut deux secondes à 8 Kio/s (quatre fois celle du défaut), une seconde de silence rend 8 Kio ; au-delà, Busy ; le défaut des autres journaux est vérifié par service-log",
            KernelImage::RateProbe,
            &["rate-probe: granted 8 KiB/s: burst of "],
        ),
        driver_scenario(
            "receive-tag",
            "receive+tag (0.14.0) : le service reçoit RECEIVE, SEND, DUPLICATE et TRANSFER sur son propre point de réception, jamais MANAGE ; il y étiquette une poignée dans l'espace SERVER_TAG, la copie avec son étiquette, la révoque avec sa copie ; révoquer hors de cet espace et détruire le point de réception sont refusés (sans +tag : scénario start-caps)",
            KernelImage::TagProbe,
            &[
                "tag: receive+tag gives RECEIVE, SEND, DUPLICATE, TRANSFER, never MANAGE",
                "tag: a handle tagged on its own endpoint, copied with its tag",
                "tag: its own tags revoked, never beyond them, the endpoint not destroyable",
            ],
        ),
        driver_scenario(
            "spawn",
            "lancer depuis un processus (0.12.0) : un service qui ne tient que l'image de démarrage lance un enfant sur son propre quota avec basalte_sys::spawn ; l'enfant reçoit arguments, environnement, dossier et une poignée nommée, lit son identifiant au noyau (le parent le retrouve) et le nombre de cœurs sans capacité ; un enfant déborde de sa pile et l'apprend lui-même par son relais de faute ; un enfant meurt d'une faute que le parent lit (cause, adresse, instruction) ; une poignée que le lanceur n'a pas et un quota au-delà du sien sont refusés ; le journal déclaré log+give passe à un enfant, qui y écrit sous le nom du parent et relit son espace de noms héritable (0.13.0) ; le quota revient (journal sans +give : scénario service-log)",
            KernelImage::Spawn,
            &[
                "spawned: args spawned|args|un|deux trois, env SILEX=1 LANG=fr, cwd /data, handle note; cpu count and own id read without capability",
                "spawner: child got its arguments, environment, directory and named handle; its id came from the kernel",
                "spawned: thread 'main' has overflowed its stack (fault in the guard page, reported to the process itself)",
                "spawner: child fault seen by its parent (page fault at 0x10, instruction in its image)",
                "spawner: a handle it does not hold and a quota beyond its own refused",
                "spawner: child of spawner, writing through the log it was given",
                "spawned: namespace /data and / read, inheritable",
                "spawner: its log given to a child (log+give), namespace passed",
                "spawner: children killed while their line was written",
                "spawner: quota back after its children",
            ],
        ),
        shared_image_scenario(
            "shared-image",
            "image partagée en lecture seule (0.17.0, A1 et A25 de Pyrite) : un service boot-image+give projette sans copie une entrée de données de 64 Mio de l'image de démarrage, plus vite que la copie et sans débit que ses tables ; deux enfants lancés avec leur texte projeté depuis l'image (Loader::spawn_from) lisent en même temps les mêmes octets par la fenêtre donnée ; une écriture dans la fenêtre ou dans le texte projeté faute ; aucun droit d'écriture ne s'en déduit",
            "",
        ),
        shared_image_scenario(
            "shared-image-smp4",
            "comme shared-image sur 4 processeurs : les deux lecteurs tournent sur des cœurs différents, la mort de l'enfant fautif retire sa projection sans troubler l'autre",
            "4",
        ),
        Scenario {
            name: "service-log",
            purpose: "noyau de dist, sans appel de développement : init et un service écrivent leurs lignes par un journal de service (capacité log du manifeste), sous leur nom, au journal du noyau et à l'écran tant qu'aucun service ne l'a pris ; une ligne ne peut pas en imiter une autre, le débit est borné et les lignes refusées sont comptées",
            kernel_features: &[],
            boot_features: &[],
            kernel_image: KernelImage::ServiceLog,
            expects: vec![
                contains(&format!("silex {version}")),
                contains(KERNEL_SHIPPED),
                contains(INIT_ENTERED),
                contains("init: started"),
                contains(START_CAPS_NONE_KEPT),
                contains("log-probe: ready, no debug_write in this kernel"),
                contains("log-probe: log without +give, not given to a child"),
                contains("log-probe: one line?kernel: forged"),
                contains("log-probe: 5 lines dropped"),
                contains("log-probe: flood over, writing again"),
                contains("log-probe: at rest"),
                contains(KERNEL_IDLE),
                contains(SCREEN_CAPTURED),
            ],
            // Jamais fini : la sonde attend, QEMU est tué après le repos
            // annoncé et la capture de l'écran.
            exit_code: None,
            forbids_before_input: &[],
            // « \nkernel: forged » : une ligne à part, écrite au nom du
            // noyau par un service.
            forbids: vec![
                KERNEL_DEVELOPMENT,
                TEST_KERNEL_LINE,
                INIT_EXITED,
                "panic:",
                "FAILED",
                "\nkernel: forged",
                "by debug_write",
                SCREEN_HANDED,
            ],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            // Personne ne projette le tampon d'écran : le noyau y écrit
            // tout, lignes d'`init` et du service comprises.
            screen: Some(ScreenCheck {
                after: KERNEL_IDLE,
                kind: ScreenKind::Lines(KERNEL_IDLE),
                release: "",
            }),
            wall: None,
        },
        power_scenario(
            "power-off",
            "un service qui tient la capacité power éteint la machine par l'état S5 de l'ACPI (blocs de contrôle de la FADT, types de sommeil du paquet _S5 de la DSDT) : QEMU finit de lui-même ; avant cela, un service sans la capacité a présenté 64 poignées à system_power pour les deux demandes, toutes refusées",
            &[],
            KernelImage::PowerOff,
            &[
                "power: off by ACPI S5 (PM1a 0x604 type 0), reboot by the ACPI reset register, port 0xcf9, triple fault",
                POWER_BYSTANDER,
                "power-probe: capability checked, asking for power off",
                "power: off requested, entering ACPI S5",
            ],
            &[
                POWER_STUCK,
                "power: reboot",
                "power: reset",
                "still running, the request",
            ],
            EXIT_POWER_OFF,
        ),
        power_scenario(
            "power-off-stuck",
            "une machine qui ignore l'arrêt (noyau de test : rien n'est écrit) : system_power rend TimedOut au service, le noyau le dit, et le système continue jusqu'à la fin de ses vérifications",
            &["selftest-power-stuck"],
            KernelImage::PowerOff,
            &[
                POWER_BYSTANDER,
                "power: off requested, entering ACPI S5",
                POWER_STUCK,
                "power-probe: still running, the request timed out",
                ALL_PASSED,
            ],
            &["power: reboot", "power: reset"],
            EXIT_SUCCESS,
        ),
        power_scenario(
            "power-reboot",
            "un service qui tient la capacité power redémarre la machine : le premier moyen, le registre de réinitialisation de la FADT, suffit ; QEMU, lancé avec -no-reboot, finit de lui-même",
            &[],
            KernelImage::PowerReboot,
            &[
                POWER_BYSTANDER,
                "power-probe: capability checked, asking for a reboot",
                "power: reboot requested",
                "power: reset by the ACPI reset register",
            ],
            &[
                "power: reset by port 0xcf9",
                "power: reset by triple fault",
                "entering ACPI S5",
                "still running, the request",
            ],
            EXIT_RESET,
        ),
        power_scenario(
            "power-reboot-fallback",
            "redémarrage quand ni le registre de l'ACPI ni le port 0xCF9 ne servent (noyau de test : les deux écritures sont sautées) : le dernier moyen, une triple faute, réinitialise la machine",
            &["selftest-reboot-fallback"],
            KernelImage::PowerReboot,
            &[
                POWER_BYSTANDER,
                "power: reboot requested",
                "power: reset by triple fault",
            ],
            &[
                "power: reset by the ACPI",
                "power: reset by port 0xcf9",
                "entering ACPI S5",
                "still running, the request",
            ],
            EXIT_TRIPLE_FAULT,
        ),
        smbios_scenario(
            "smbios",
            "copie des tables SMBIOS remise au seul service qui déclare smbios (noyau de test : il joue le chargeur et cherche lui-même le point d'entrée, que le chargeur épinglé ne transmet pas encore) : point d'entrée et table vérifiés contre la carte mémoire, copie scellée en lecture seule, relue par le service qui dit le fabricant et la version du micrologiciel ; un service sans la capacité ne tient aucune mémoire",
            &["selftest-smbios"],
            &[
                contains("smbios: selftest: the kernel plays the loader"),
                Expect::NumbersIn(&[("smbios: version ", 2, 3), (", ", 64, 65472)]),
                Expect::NumbersIn(&[("smbios: copied for init (", 128, 65536)]),
            ],
            &[Expect::AnyOrder(vec![
                contains(SMBIOS_BYSTANDER),
                Expect::NumbersIn(&[("smbios-probe: SMBIOS ", 2, 3), (", ", 2, 4096)]),
                contains("smbios-probe: firmware vendor \""),
            ])],
            &[
                "smbios: refused",
                "smbios: not given",
                "no SMBIOS copy handed",
            ],
        ),
        Scenario {
            machine: "smbios-entry-point-type=64",
            ..smbios_scenario(
                "smbios-v3",
                "le même, la machine offrant un point d'entrée SMBIOS 3 (ancre _SM3_, adresse de table sur 64 bits) : le noyau de test le préfère à l'ancien, la copie porte la version 3",
                &["selftest-smbios"],
                &[
                    contains("smbios: selftest: the kernel plays the loader"),
                    Expect::NumbersIn(&[("smbios: version 3.", 0, 99), (", ", 64, 65472)]),
                    Expect::NumbersIn(&[("smbios: copied for init (", 128, 65536)]),
                ],
                &[Expect::AnyOrder(vec![
                    contains(SMBIOS_BYSTANDER),
                    Expect::NumbersIn(&[("smbios-probe: SMBIOS 3.", 0, 99), (", ", 2, 4096)]),
                    contains("smbios-probe: firmware vendor \""),
                ])],
                &[
                    "smbios: refused",
                    "smbios: not given",
                    "no SMBIOS copy handed",
                ],
            )
        },
        smbios_scenario(
            "smbios-absent",
            "chargeur qui ne transmet pas de point d'entrée SMBIOS (bloc de démarrage sans le drapeau BOOT_INFO_SMBIOS, celui du chargeur épinglé) : le noyau ne lit rien au-delà du bloc et démarre comme avant, aucune copie n'est remise, le service qui déclare smbios le constate",
            &[],
            &[contains("smbios: not given by the loader")],
            &[Expect::AnyOrder(vec![
                contains(SMBIOS_BYSTANDER),
                contains(SMBIOS_NOT_HANDED),
            ])],
            &["smbios: version", "smbios: copied", "smbios: refused"],
        ),
        smbios_scenario(
            "smbios-refused",
            "point d'entrée SMBIOS annoncé dans la mémoire distribuable (noyau de test) : la carte mémoire l'interdit, le noyau ne lit pas un octet à cette adresse, le dit et ne remet rien",
            &["selftest-smbios-refused"],
            &[contains(
                "smbios: refused (entry point outside readable firmware memory), nothing handed",
            )],
            &[Expect::AnyOrder(vec![
                contains(SMBIOS_BYSTANDER),
                contains(SMBIOS_NOT_HANDED),
            ])],
            &["smbios: version", "smbios: copied", "smbios: not given"],
        ),
        Scenario {
            name: "dist-checks",
            purpose: "noyau de dist, service status fini en code 0 après ses vérifications : aucun repos annoncé pendant son attente à échéance",
            kernel_features: &[],
            boot_features: &[],
            kernel_image: KernelImage::DistChecks,
            expects: vec![
                contains(&format!("silex {version}")),
                contains(KERNEL_SHIPPED),
                contains(ENTRY_OK),
                contains(INIT_ENTERED),
                contains("init: started"),
                contains(ALL_PASSED),
            ],
            // Fin en code 0 : la machine s'arrête en succès. Le repos
            // annoncé pendant l'attente de 20 ms des vérifications (une
            // échéance inscrite) fait échouer le scénario.
            exit_code: Some(EXIT_SUCCESS),
            forbids_before_input: &[],
            forbids: vec![
                KERNEL_DEVELOPMENT,
                TEST_KERNEL_LINE,
                INIT_EXITED,
                KERNEL_IDLE,
                "panic:",
                "FAILED",
                "init: check",
            ],
            input: vec![],
            max_count: &[],
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            slow: false,
            serial: false,
            timeout: None,
            screen: None,
            wall: None,
        },
    ]
}

/// Constructions qu'exigent les scénarios `selected`, chacune une fois,
/// dans l'ordre (paquet, fonctionnalités) : le noyau de chaque scénario et
/// son chargeur (Galet). Une variante qu'aucun scénario choisi n'emploie
/// n'est pas construite.
pub fn variants(selected: &[Scenario]) -> Vec<Variant> {
    let mut variants: Vec<Variant> = Vec::new();
    for scenario in selected {
        variants.push(Variant::new(
            scenario.kernel_image.kernel_package(),
            scenario.kernel_features,
        ));
        variants.push(Variant::new(Package::Boot, scenario.boot_features));
    }
    variants.sort();
    variants.dedup();
    variants
}

#[cfg(test)]
mod tests {
    /// `BASALTE_TEST_SMP` (0.16.0) : un scénario sans `-smp` passe sur `n`
    /// processeurs, sa ligne `smp: 1 cpu online` devient celle des `n`, un
    /// processeur absent le fait échouer ; un scénario qui fixe déjà ses
    /// processeurs ne change pas ; `1` ne change rien.
    #[test]
    fn a_scenario_without_smp_runs_on_the_requested_cpus() {
        let all = super::scenarios("0.0.0");
        let boot = all.iter().find(|s| s.name == "boot").unwrap().clone();
        let four = super::on_cpus(boot.clone(), "4");
        assert_eq!(four.smp, "4");
        assert!(!four.expects.contains(&super::contains(super::SMP_ONE)));
        assert!(
            four.expects
                .contains(&super::contains("smp: 4 cpus online, tsc skew < "))
        );
        assert!(four.forbids.contains(&super::SMP_NOT_STARTED));
        // Les sondes `smp:` : 4 cœurs en service, une accélération exigée.
        assert!(
            four.expects
                .contains(&super::contains("smp: 4 cpus serve threads"))
        );
        assert!(
            !four
                .expects
                .contains(&super::contains(super::SMP_SERVE_ONE))
        );
        // L'accélération n'y est pas exigée (machines qui se partagent
        // l'hôte) ; `boot-smp*` l'exigent.
        assert!(four.expects.contains(&super::SPEEDUP_ANY));
        assert!(!four.expects.contains(&super::SPEEDUP_SMP));
        let smp4 = all.iter().find(|s| s.name == "boot-smp4").unwrap();
        assert!(smp4.expects.contains(&super::SPEEDUP_SMP));
        assert!(
            super::SPEEDUP_SMP
                .matches("speedup: 4 threads ran a computation 130 hundredths as fast as one")
        );
        assert!(
            !super::SPEEDUP_SMP
                .matches("speedup: 4 threads ran a computation 129 hundredths as fast as one")
        );
        assert!(
            super::SPEEDUP_ANY
                .matches("speedup: 1 threads ran a computation 97 hundredths as fast as one")
        );
        let one = super::on_cpus(boot.clone(), "1");
        assert_eq!(one.smp, boot.smp);
        assert_eq!(one.expects, boot.expects);
        let fixed = all
            .iter()
            .find(|s| s.name == "no-trampoline")
            .unwrap()
            .clone();
        let same = super::on_cpus(fixed.clone(), "8");
        assert_eq!((same.smp, same.expects), (fixed.smp, fixed.expects));
    }

    /// 0.17.1 : l'accélération exigée par `boot-smp*` n'est vérifiée que si
    /// l'hôte la permet ; sinon la ligne est seulement attendue, toutes les
    /// autres lignes `smp:` (correction) le restent.
    #[test]
    fn the_required_speedup_is_dropped_when_the_host_cannot_give_it() {
        let all = super::scenarios("0.0.0");
        let smp8 = all.iter().find(|s| s.name == "boot-smp8").unwrap().clone();
        assert_eq!(super::simulated_cpus(&smp8), 8);
        assert!(super::demands_speedup(&smp8));
        let kept = super::with_speedup(smp8.clone(), true);
        assert_eq!(kept.expects, smp8.expects);
        let relaxed = super::with_speedup(smp8.clone(), false);
        assert!(!super::demands_speedup(&relaxed));
        assert!(relaxed.expects.contains(&super::SPEEDUP_ANY));
        assert_eq!(relaxed.expects.len(), smp8.expects.len());
        assert!(
            relaxed
                .expects
                .contains(&super::contains("smp: 8 cpus serve threads"))
        );
        assert!(relaxed.expects.contains(&super::SMP_RACE_LINE));
        let boot = all.iter().find(|s| s.name == "boot").unwrap();
        assert_eq!(super::simulated_cpus(boot), 1);
        assert!(!super::demands_speedup(boot));
    }

    use super::*;

    fn contains(s: &str) -> Expect {
        Expect::Contains(s.to_string())
    }

    #[test]
    fn every_scenario_has_a_unique_name_and_a_one_line_purpose() {
        let all = scenarios("1.2.3");
        for (i, s) in all.iter().enumerate() {
            assert!(!s.purpose.trim().is_empty(), "{}", s.name);
            assert!(!s.purpose.contains('\n'), "{}", s.name);
            assert!(
                all[..i].iter().all(|other| other.name != s.name),
                "{} en double",
                s.name
            );
        }
    }

    #[test]
    fn frames_expectation_bounds_the_total_too() {
        let e = [Expect::Frames { min: 100, max: 200 }];
        assert!(check_output("frames: 150 free of 200\n", &e).is_ok());
        assert!(check_output("frames: 150 free of 201\n", &e).is_err());
        let err = check_output("rien\n", &e).unwrap_err();
        assert!(err.contains("m <= 200"), "{err}");
    }

    #[test]
    fn every_scenario_but_big_memory_runs_with_the_common_memory() {
        for s in scenarios("1.2.3") {
            let expected = match s.name {
                "big-memory" => 8192,
                // 0.17.0 : 64 Mio de données dans l'image, copiés aussi.
                "shared-image" | "shared-image-smp4" => 512,
                _ => MEMORY_MIB,
            };
            assert_eq!(s.memory_mib, expected, "{}", s.name);
        }
    }

    #[test]
    fn big_memory_expects_a_frame_count_of_8_gib_and_a_working_kernel() {
        let s = scenarios("1.2.3")
            .into_iter()
            .find(|s| s.name == "big-memory")
            .unwrap();
        const VERSION: &str = "1.2.3";
        assert_eq!(s.exit_code, Some(EXIT_SUCCESS));
        assert!(s.kernel_features.is_empty() && s.boot_features.is_empty());
        // Sortie relevée avec 8 Gio (KVM) : 8185 Mio utilisables,
        // 2 087 673 trames (métadonnées de l'allocateur déduites).
        let output = format!(
            "silex {VERSION}\nmemory: 8185 MiB usable\npaging: lower half unmapped\n\
             paging: physmap aliases checked (27 pages)\n{NON_RAM_UNMAPPED}\n\
             {USABLE_MAPPED}\nbootimg: 1 file, init 10256 bytes\ntime: utc 1796722784\nframes: 2087673 free of 2087673\ndma: 16 MiB at 0x1000000\nheap: ok\ntraps: ok\nioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)\ntsc: 3687 MHz, measured\napic: x2apic, timer 100 Hz\ntimer: 10 ticks\nsmp: 1 cpu online\nacpi: 9 tables copied for init (9464 bytes)\ndmesg: readable by init at index 8 (64 KiB)\nframebuffer: 1280x800, stride 1280, bgr at index 4\ndevices: ECAM 0xe0000000-0xf0000000 derivable (1 range), 2 reserved firmware ranges refused\ncaps: ok\ncpu: smep smap umip, xsave 832 bytes\ncpu: kpti off (rdcl_no)\nspec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune\nentry: ok\npcid: off\nuser: init entered at 120 ms\ninit: started\ninit: kept 0 start capabilities, closed 10\npcid: page removed while inactive unreadable after reload\nfault: faulty child killed alone, dead with vector 14 at its address\nsched: alternated 3 times\ntls: ok\nfpu: ok\nclock: utc 1796722784\nwait: deadline never early, waiters woken in order, thread ends notified\nidle: timer interrupts taken while the core rested\nfutex: 2 woken by one wake, refusals and deadline checked\nlazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces\nbig: 600-page seal resumed on WouldBlock, its death served in bounded steps\nresched: a lower band woke init, which ran before the caller resumed\ntree: kill took the subtree, granted handles used, a self-kill never resumed\norphan: a computing grandchild killed its parent, its loaded state forgotten at its end\nreap: a killed child died while another computed alone\ncalls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused\nping: sending 1\npong: received 1, replying 2\nping: received 2\ntransfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved\nsurface: one page shared by handle, read-only for the receiver, written by one and read live by the other\ndeath: server died holding 1 call (peer closed), 2 queued calls kept\ndestroy: 2 queued callers closed, 2 queued receivers refused\nmulti: 3 receivers served 30 calls\nnotify: interrupt woke server\ntimeout: ok\npeer: closed ok\nrevoke: 4 handles closed (1 queued), 1 queued call cancelled\nfast: 398 of 400 switches direct\nfast: 400 of 400 switches direct while a teardown had 23 steps left\nwindow: buffer outside its window refused\nuaf: last endpoint handle moved to a dying receiver, record held by the waiting caller\nlend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back\nsmp: 1 cpus serve threads\nspeedup: 1 threads ran a computation 100 hundredths as fast as one\nsmp: 20 passes of 2 threads x 20000 increments under a futex lock, none lost (0 waits)\nsmp: clock page never backwards over 10000 handoffs between two threads\nsmp: page unmapped while another thread read it: clean fault at its address, no stale read\nsmp: a process killed while its 1 threads computed ended, killed\nfault: exact instruction checked, unknown status pages refused\nfault: probe killed (page fault at 0x0)\nfault: probe killed (stack overflow at 0x503ffffff8)\nfault: probe killed (kernel read at 0xffffffff80000000, protection)\nfault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted\nvm: 4096 MiB mapped, first and last page touched\nabi: hostile arguments refused\nacpi-ro: 9 tables copied, MADT local APIC at 0xfee00000, writable map refused\ndmesg-ro: 4000 bytes of kernel log read at index 8, live, writable map refused\nframebuffer-rw: 1280x800, first and last pixels written and read back\ninit: all checks passed\npcid: 1 reloads after an inactive unmap, all flushed\nphysmap: 2 large pages split by seals, 2 kernel frames\n"
        );
        assert!(check_output(&output, &s.expects).is_ok());
        // La même sortie avec la mémoire des autres scénarios (256 Mio)
        // ne suffit pas : ni la mémoire utilisable, ni les trames.
        let small = output
            .replace("8185 MiB", "253 MiB")
            .replace("2087673 free of 2087673", "64000 free of 64000");
        assert!(check_output(&small, &s.expects).is_err());
        let few_frames = output.replace("2087673 free of 2087673", "64000 free of 64000");
        assert!(check_output(&few_frames, &s.expects).is_err());
        // Plus de trames que 8 Gio n'en contiennent : incohérent.
        let too_many = output.replace("2087673 free of 2087673", "2097153 free of 2097153");
        assert!(check_output(&too_many, &s.expects).is_err());
    }

    #[test]
    fn budget_scenario_bounds_the_cpu_time_and_the_waits_and_runs_alone() {
        let s = named("budget");
        assert!(s.serial);
        assert_eq!(s.kernel_features, ["selftest-budget"]);
        let line =
            |n: u64, k: u64| format!("budget: {n} ms of cpu in 1000 ms, throttled {k} times");
        assert!(BUDGET_LINE.matches(&line(200, 10)));
        assert!(BUDGET_LINE.matches(&line(150, 8)));
        assert!(BUDGET_LINE.matches(&line(260, 8)));
        for (n, k) in [(149, 10), (261, 10), (1000, 0), (200, 7), (20, 10)] {
            assert!(!BUDGET_LINE.matches(&line(n, k)), "{n} {k}");
        }
        assert!(!BUDGET_LINE.matches("budget: 200 ms of cpu in 999 ms, throttled 10 times"));
        assert!(!BUDGET_LINE.matches("budget: ms of cpu in 1000 ms, throttled 10 times"));
        assert!(BUDGET_LINE.describe().contains("150 <= n <= 260"));
    }

    #[test]
    fn ipc_bench_runs_alone_in_both_modes_and_bounds_its_median() {
        for (name, forced, other) in [
            ("ipc-bench", "test-kpti-off", "on"),
            ("ipc-bench-kpti", "test-kpti-on", "off"),
        ] {
            let s = named(name);
            assert!(s.serial, "{name}");
            assert_eq!(s.kernel_features, ["ipc-bench", forced]);
            assert!(s.expects.contains(&SPEC_COST_LINE), "{name}");
            assert!(s.expects.contains(&IPC_ROUND_TRIP_LINE), "{name}");
            assert!(s.expects.contains(&IPC_REVOKE_LINE), "{name}");
            // Mode écrit différent du mode forcé : refusé.
            let wrong = format!(", kpti {other}, pcid ");
            assert!(s.forbids.iter().any(|f| *f == wrong), "{name}");
            assert!(s.forbids.contains(&"FAILED"), "{name}");
        }
        let line = |n: u64, calls: u64| {
            format!("ipc: round trip {n} ns (median of {calls}, kpti off, pcid on, ibpb on)")
        };
        assert!(IPC_ROUND_TRIP_LINE.matches(&line(1392, 100_000)));
        assert!(IPC_ROUND_TRIP_LINE.matches(&line(BENCH_MAX_SWITCH_NS, 100_000)));
        assert!(!IPC_ROUND_TRIP_LINE.matches(&line(0, 100_000)));
        assert!(!IPC_ROUND_TRIP_LINE.matches(&line(BENCH_MAX_SWITCH_NS + 1, 100_000)));
        assert!(!IPC_ROUND_TRIP_LINE.matches(&line(1392, 99_999)));
        let revoke = |n: u64, h: u64| format!("ipc: revoke {n} ns per handle ({h} handles)");
        assert!(IPC_REVOKE_LINE.matches(&revoke(20, 1_000)));
        assert!(!IPC_REVOKE_LINE.matches(&revoke(0, 1_000)));
        assert!(!IPC_REVOKE_LINE.matches(&revoke(20, 999)));
        assert!(!IPC_REVOKE_LINE.matches(&revoke(BENCH_MAX_CALL_NS + 1, 1_000)));
    }

    #[test]
    fn interrupt_17_scenario_requires_the_kernel_to_survive_foreign_vectors() {
        let s = named("interrupt-17");
        assert_eq!(s.kernel_features, ["selftest-interrupt-17"]);
        let ok = format!(
            "silex 1.2.3\nheap: ok\ntraps: ok\ninterrupt-17: sending\n{INTERRUPT_17_LINE}\n\
             caps: ok\ninit: all checks passed\n"
        );
        assert!(verdict(&s, &ok, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        let panicked = "silex 1.2.3\nheap: ok\ntraps: ok\ninterrupt-17: sending\n\
                        panic: unexpected interrupt (vector 17) on an exception vector\n";
        assert!(verdict(&s, panicked, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
        let misaligned = "silex 1.2.3\nheap: ok\ntraps: ok\ninterrupt-17: sending\n\
                          panic: traps: misaligned trap frame (vector 17)\n";
        assert!(verdict(&s, misaligned, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
        let uncounted = ok.replace(INTERRUPT_17_LINE, "interrupt-17: nothing counted");
        assert!(verdict(&s, &uncounted, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    /// 0.6.13 (relecture m5) : la ligne coincée est étranglée, `init`
    /// avance à côté et tue le pilote.
    #[test]
    fn irq_storm_requires_the_stuck_line_to_be_throttled_and_its_driver_killed() {
        let s = named("irq-storm");
        assert!(s.expects.contains(&IRQ_STUCK_LINE));
        assert!(s.expects.contains(&contains(IRQ_FOREIGN_LINE)));
        assert!(s.expects.contains(&contains(IRQ_ACK_LINE)));
        assert!(s.expects.contains(&IRQ_KILLED_LINE));
        let line = |held: u64, ticks: u64, loops: u64| {
            format!(
                "irq-storm: stuck line throttled to {held} interrupts in {ticks} ticks, init \
                 ran {loops} loops beside it"
            )
        };
        assert!(IRQ_STUCK_LINE.matches(&line(10, 10, 40_000)));
        // Tempête non étranglée : des centaines d'interruptions.
        assert!(!IRQ_STUCK_LINE.matches(&line(4000, 10, 40_000)));
        // `init` n'a pas avancé à côté.
        assert!(!IRQ_STUCK_LINE.matches(&line(10, 10, 3)));
        let killed = |stray: u64| {
            format!("irq-storm: driver killed during the storm, then {stray} strays in 10 ticks")
        };
        assert!(IRQ_KILLED_LINE.matches(&killed(10)));
        // Plus de tempête après la mort du pilote : rien n'est prouvé.
        assert!(!IRQ_KILLED_LINE.matches(&killed(0)));
        assert!(!IRQ_KILLED_LINE.matches(&killed(4000)));
        // L'ancienne ligne (aucun fil n'avançait) est refusée.
        assert!(
            !IRQ_STUCK_LINE
                .matches("irq-storm: stuck line held 4000 interrupts, 20 ticks served, one signal")
        );
    }

    /// 0.6.17 : le journal du noyau arrive entier dans la région préservée.
    #[test]
    fn dmesg_scenario_requires_the_region_to_be_read_back_whole() {
        let s = named("dmesg");
        assert_eq!(s.kernel_features, ["selftest-dmesg"]);
        let line = |n: u64| {
            format!(
                "dmesg-test: region read back as the loader will, {n} bytes from the banner to \
                 the last line"
            )
        };
        let out = |tail: &str| {
            format!(
                "silex 1.2.3\nheap: ok\n{DMESG_PRESERVED}\n{tail}\ncaps: ok\ninit: all checks \
                 passed\n"
            )
        };
        assert!(verdict(&s, &out(&line(900)), &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        // Région vide ou plus grande que la zone de texte : refusé.
        assert!(verdict(&s, &out(&line(0)), &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        assert!(verdict(&s, &out(&line(70_000)), &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        // Région refusée à la relecture : panique du noyau de test.
        let refused = out("panic: dmesg-test: region refused (TextChecksum)");
        assert!(verdict(&s, &refused, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        // Région non prise.
        let none = out(&line(900)).replace(DMESG_PRESERVED, "dmesg: not preserved (no region)");
        assert!(verdict(&s, &none, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    /// 0.6.17 : une panique arrive dans la région préservée, drapeau levé.
    #[test]
    fn dmesg_panic_scenario_requires_the_panic_in_the_region() {
        let s = named("dmesg-panic");
        assert_eq!(s.kernel_features, ["selftest-dmesg-panic"]);
        assert_eq!(s.exit_code, Some(EXIT_FAILURE));
        let out = |verdict: &str| {
            format!(
                "silex 1.2.3\n{DMESG_PRESERVED}\ndmesg-test: region read back as the loader \
                 will, 900 bytes from the banner to the last line\npanic: dmesg-test: \
                 deliberate panic\n  at kernel/src/selftest.rs:1\ndmesg-test: {verdict}\n"
            )
        };
        let kept = "panic flag set, message and place kept in the region";
        assert!(verdict(&s, &out(kept), &RunEnd::Exited(EXIT_FAILURE), &[]).is_ok());
        for bad in [
            "FAILED, no panic flag",
            "FAILED, region refused",
            "FAILED, message not in the region",
        ] {
            assert!(verdict(&s, &out(bad), &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
        }
    }

    /// 0.6.19 : les trois scénarios de panique à l'écran tiennent la
    /// panique, capturent l'écran, puis libèrent le noyau d'un octet.
    #[test]
    fn panic_screen_scenarios_hold_capture_then_release() {
        for (name, feature, line) in [
            ("screen-panic", "selftest-panic", "panic: selftest"),
            (
                "screen-panic-late",
                "selftest-panic-after-init",
                "panic: selftest after init",
            ),
            (
                "bad-pixel-format",
                "selftest-bad-pixel-format",
                "panic: invalid boot info: bad pixel format",
            ),
        ] {
            let s = named(name);
            assert_eq!(
                s.kernel_features,
                [feature, "selftest-panic-hold"],
                "{name}"
            );
            assert_eq!(s.exit_code, Some(EXIT_FAILURE));
            assert_eq!(s.screen, Some(PANIC_SCREEN));
            let capture = s.inputs_with_capture(std::path::Path::new("p.ppm"));
            assert_eq!(capture[0].trigger, PANIC_CAPTURE);
            assert!(capture[0].text.ends_with("\x01cg"), "{name}");
            let handed = if name == "screen-panic-late" {
                "screen: handed to a service\n"
            } else {
                ""
            };
            // 0.6.29 : l'écran est ouvert (ou refusé) dès l'entrée, puis
            // viennent les traces précoces.
            let early = match name {
                "screen-panic" => format!("screen: 1280x800\n{START_CPU}\n"),
                "bad-pixel-format" => {
                    format!("screen: none (Refused(Format))\n{START_CPU}\n{START_CONTRACT}\n")
                }
                _ => String::new(),
            };
            let out = format!("silex 1.2.3\n{early}{handed}{line}\n  at x.rs:1\n{PANIC_HOLD}\n");
            assert!(
                verdict(&s, &out, &RunEnd::Exited(EXIT_FAILURE), &[]).is_ok(),
                "{name}"
            );
            let unheld = out.replace(PANIC_HOLD, "");
            assert!(verdict(&s, &unheld, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
        }
        // Sans tampon d'écran : démarrage complet, aucune capture.
        let s = named("no-framebuffer");
        assert_eq!(s.kernel_features, ["selftest-no-framebuffer"]);
        assert_eq!((s.screen, s.uses_monitor()), (None, false));
        let out = "silex 1.2.3\nscreen: none (Refused(NoFramebuffer))\nframebuffer: none (no \
                   framebuffer)\nframebuffer-rw: none\ninit: all checks passed\n";
        assert!(verdict(&s, out, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        let with = out.replace("screen: none (Refused(NoFramebuffer))", "screen: 1280x800");
        assert!(verdict(&s, &with, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    /// 0.6.24 : sur un hôte virtualisé la cible de démarrage n'est pas
    /// vérifiée ; les bornes des coûts le restent.
    #[test]
    fn a_virtual_host_shows_the_boot_time_without_checking_the_target() {
        let physical = "processor\t: 0\nflags\t\t: fpu vme sse2 vmx smap\nbugs\t: x\n";
        let virtualized = "processor\t: 0\nflags\t\t: fpu vme hypervisor sse2 svm\n";
        assert!(!host_is_virtual(physical));
        assert!(host_is_virtual(virtualized));
        assert!(!host_is_virtual(""));
        // Le mot ailleurs que dans les drapeaux, ou en partie de mot : non.
        assert!(!host_is_virtual(
            "model name\t: hypervisor\nflags\t: fpu nohypervisor\n"
        ));

        // Sur un hôte virtualisé : bornes absolues, démarrage ignoré.
        let s = named("bench");
        let out = |c: u64| {
            format!(
                "{INIT_ENTERED}150 ms\nbench: null call {c} ns, thread switch 351 ns, process switch 604 ns\n"
            )
        };
        assert!(check_bench(&s, &out(93), true, true).is_ok());
        assert!(check_bench(&s, &out(5_000), true, true).is_err());
        let i = named("ipc-bench");
        let ipc = |rt: u64| {
            format!("{INIT_ENTERED}150 ms\nipc: round trip {rt} ns\nipc: revoke 6 ns per handle\n")
        };
        assert!(check_ipc_bench(&i, &ipc(1_500), true, true).is_ok());
        assert!(check_ipc_bench(&i, &ipc(50_000), true, true).is_err());
    }

    /// Sortie d'un banc de valeurs nominales `nominal` : démarrage de
    /// `boot` tours de référence (tour de 400 ns), champs relatifs `ratios`.
    fn relative_output(nominal: &Nominal, boot: u64, ratios: &[u64]) -> String {
        let mut line = String::new();
        for (&(text, _, _), v) in nominal.fields.iter().zip(ratios) {
            line.push_str(&format!("{text}{v}"));
        }
        format!(
            "{REFERENCE_LINE}400 ns\n{BOOT_WORK_LINE}{} us outside the clock waits\n{line} (per mille of the reference)\n",
            boot * 400 / 1000
        )
    }

    /// 0.24.0 : chaque banc a ses valeurs nominales ; à leur marge près
    /// accepté, au-delà refusé en nommant la mesure, ×1,5 toujours
    /// refusé, et une ligne absente est une erreur qui n'est pas relancée.
    #[test]
    fn bench_measures_are_judged_against_the_reference_work() {
        for (name, nominal) in BENCH_NOMINALS {
            let s = named(name);
            let check = |out: &str| {
                if s.expects.contains(&BENCH_LINE) {
                    check_bench(&s, out, true, false)
                } else {
                    check_ipc_bench(&s, out, true, false)
                }
            };
            let values: Vec<u64> = nominal.fields.iter().map(|f| f.2).collect();
            let at =
                |percent: u64| -> Vec<u64> { values.iter().map(|v| v * percent / 100).collect() };
            let ok = relative_output(nominal, nominal.boot, &values);
            assert_eq!(check(&ok), Ok(()), "{name}");
            let edge = relative_output(nominal, nominal.boot * 129 / 100, &at(124));
            assert_eq!(check(&edge), Ok(()), "{name}");
            // Une mesure à ×1,5 : refusée, nommée, relancée.
            for (k, &(_, what, _)) in nominal.fields.iter().enumerate() {
                let mut ratios = values.clone();
                ratios[k] = ratios[k] * 3 / 2;
                let err = check(&relative_output(nominal, nominal.boot, &ratios)).unwrap_err();
                assert!(err.contains(what) && is_bench_miss(&err), "{name} : {err}");
            }
            let err = check(&relative_output(nominal, nominal.boot * 3 / 2, &values)).unwrap_err();
            assert!(
                err.contains("démarrage") && is_bench_miss(&err),
                "{name} : {err}"
            );
            // Tout dépasse : un seul message, chaque mesure nommée.
            let err = check(&relative_output(nominal, nominal.boot * 2, &at(200))).unwrap_err();
            assert_eq!(err.matches(" ; ").count(), nominal.fields.len(), "{err}");
            // Ligne absente : erreur, pas un dépassement.
            let err = check(&ok.replace(BOOT_WORK_LINE, "x")).unwrap_err();
            assert!(!is_bench_miss(&err), "{err}");
            let err = check(&ok.replace(nominal.line, "x")).unwrap_err();
            assert!(!is_bench_miss(&err), "{err}");
            // Sans KVM : rien de jugé.
            let s2 = named(name);
            assert!(check_bench(&s2, "", false, false).is_ok());
            assert!(check_ipc_bench(&s2, "", false, false).is_ok());
        }
        // Les bancs ont tous leurs valeurs, `bench-regression` celles de
        // `bench`.
        for s in scenarios("0.0.0") {
            if s.expects.contains(&BENCH_LINE) || s.expects.contains(&IPC_ROUND_TRIP_LINE) {
                assert!(nominal_of(s.name).is_some(), "{}", s.name);
            }
        }
        assert!(check_bench(&named("boot"), "caps: ok\n", true, false).is_ok());
    }

    /// 0.24.0 : le scénario `bench-regression` réussit si la régression
    /// injectée est refusée au démarrage et au changement de processus,
    /// échoue sinon, et cet échec n'est pas relancé.
    #[test]
    fn the_injected_regression_must_be_refused() {
        let s = named(REGRESSION_SCENARIO);
        assert!(s.kernel_features.contains(&"bench-regression"));
        let nominal = nominal_of("bench").unwrap();
        let values: Vec<u64> = nominal.fields.iter().map(|f| f.2).collect();
        let mut slow = values.clone();
        let process = nominal
            .fields
            .iter()
            .position(|f| f.1 == "changement de processus")
            .unwrap();
        slow[process] = slow[process] * 3 / 2;
        let caught = relative_output(&nominal, nominal.boot * 3 / 2, &slow);
        assert_eq!(check_bench(&s, &caught, true, false), Ok(()));
        // Sur un hôte virtualisé ou sans KVM : rien à juger.
        assert_eq!(check_bench(&s, &caught, true, true), Ok(()));
        assert_eq!(check_bench(&s, &caught, false, false), Ok(()));
        for out in [
            relative_output(&nominal, nominal.boot, &values),
            relative_output(&nominal, nominal.boot * 3 / 2, &values),
            relative_output(&nominal, nominal.boot, &slow),
        ] {
            let err = check_bench(&s, &out, true, false).unwrap_err();
            assert!(err.contains("non refusée") && !is_bench_miss(&err), "{err}");
        }
    }

    /// 0.6.22, 0.24.0 : seul un dépassement de valeurs nominales est
    /// relancé, `BENCH_ATTEMPTS` lancements au plus, et chaque dépassement
    /// reste affiché.
    #[test]
    fn only_a_bench_miss_is_run_again_and_a_bounded_number_of_times() {
        let miss = |n: u64| format!("{BENCH_MISS}démarrage : {n} tours");
        assert!(is_bench_miss(&miss(1)));
        assert!(!is_bench_miss("délai dépassé (délai : 60 s)"));
        assert!(!is_bench_miss("attente non satisfaite : « banc : »"));

        // Réussi d'emblée : un seul lancement, rien d'ajouté.
        let mut runs = 0;
        let ok = best_bench_of(|| {
            runs += 1;
            Ok(vec!["m".to_string()])
        });
        assert_eq!((ok, runs), (Ok(vec!["m".to_string()]), 1));
        // Deux dépassements puis tenu : dit dans les mesures.
        let mut runs = 0;
        let ok = best_bench_of(|| {
            runs += 1;
            if runs < 3 {
                Err(miss(runs))
            } else {
                Ok(vec![])
            }
        })
        .unwrap();
        assert_eq!((runs, ok.len()), (3, 2));
        assert!(
            ok[0].starts_with("lancement 1 écarté, banc : démarrage : 1 tours"),
            "{}",
            ok[0]
        );
        // `BENCH_ATTEMPTS` dépassements : échec, pas un de plus.
        let mut runs = 0;
        let err = best_bench_of(|| {
            runs += 1;
            Err(miss(runs))
        })
        .unwrap_err();
        assert_eq!(runs, u64::from(BENCH_ATTEMPTS));
        let last = miss(u64::from(BENCH_ATTEMPTS));
        assert!(err.starts_with(&last) && err.contains(&miss(1)), "{err}");
        // Tout autre échec : jamais relancé, même après un dépassement.
        let mut runs = 0;
        let err = best_bench_of(|| {
            runs += 1;
            if runs == 1 {
                Err(miss(1))
            } else {
                Err("panic: x".to_string())
            }
        })
        .unwrap_err();
        assert_eq!(runs, 2);
        assert!(
            err.starts_with("panic: x") && err.contains(&miss(1)),
            "{err}"
        );
    }

    /// 0.6.20 : en diagnostic, la machine redémarre après une panique et
    /// dix secondes après le repos ; le code 0 de QEMU ne suffit pas (une
    /// triple faute le rend aussi), la ligne du noyau est exigée.
    #[test]
    fn diagnostic_scenarios_require_the_reboot_line_before_the_reset() {
        let reset = RunEnd::Exited(EXIT_RESET);
        let s = named("diag-panic");
        assert_eq!(
            s.kernel_features,
            ["selftest-diagnostic", "selftest-dmesg-panic"]
        );
        let out = format!(
            "silex 1.2.3\n{DIAGNOSTIC_ON}\n{DMESG_PRESERVED}\ndmesg-test: region read back as \
             the loader will, 900 bytes from the banner to the last line\npanic: dmesg-test: \
             deliberate panic\n  at x.rs:1\n{DMESG_PANIC_KEPT}\n{DIAGNOSTIC_PANIC}\n"
        );
        assert!(verdict(&s, &out, &reset, &[]).is_ok());
        for missing in [DIAGNOSTIC_ON, DMESG_PANIC_KEPT, DIAGNOSTIC_PANIC] {
            let cut = out.replace(missing, "");
            assert!(verdict(&s, &cut, &reset, &[]).is_err(), "{missing}");
        }
        // Arrêt par le port de test (pas de redémarrage) : échec.
        assert!(verdict(&s, &out, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
        let stuck = format!("{out}{DIAGNOSTIC_STUCK}\n");
        assert!(verdict(&s, &stuck, &reset, &[]).is_err());

        let s = named("diag-panic-early");
        assert_eq!(s.kernel_features, ["selftest-diagnostic", "selftest-panic"]);
        let out = format!("silex 1.2.3\npanic: selftest\n  at x.rs:1\n{DIAGNOSTIC_PANIC}\n");
        assert!(verdict(&s, &out, &reset, &[]).is_ok());
        let cut = out.replace(DIAGNOSTIC_PANIC, "");
        assert!(verdict(&s, &cut, &reset, &[]).is_err());

        let s = named("diag-rest");
        assert_eq!(s.kernel_image, KernelImage::Dist);
        assert_eq!(s.kernel_features, ["selftest-diagnostic"]);
        let wall = s.wall.clone().unwrap();
        assert_eq!(
            (wall.from, wall.to.as_str()),
            (KERNEL_IDLE, DIAGNOSTIC_REST)
        );
        assert!(
            wall.min >= Duration::from_millis(9_500),
            "dix secondes, pas moins"
        );
        let out = format!("silex 1.2.3\n{DIAGNOSTIC_ON}\n{KERNEL_IDLE}\n{DIAGNOSTIC_REST}\n");
        assert!(verdict(&s, &out, &reset, &[]).is_ok());
        let cut = out.replace(DIAGNOSTIC_REST, "");
        assert!(verdict(&s, &cut, &reset, &[]).is_err());
        // Sans le bit, `dist-boot` interdit toute ligne de diagnostic.
        assert!(named("dist-boot").forbids.contains(&"diagnostic:"));
    }

    #[test]
    fn irq_storm_counts_every_trigger_and_at_most_one_signal_each() {
        let s = named("irq-storm");
        assert_eq!(s.kernel_features, ["selftest-irq-storm"]);
        let line = |t: u64, n: u64| format!("irq-storm: {t} triggers, {n} signals, one per ack");
        assert!(IRQ_STORM_LINE.matches(&line(10_001, 2)));
        assert!(IRQ_STORM_LINE.matches(&line(10_001, 10_001)));
        assert!(!IRQ_STORM_LINE.matches(&line(10_000, 40)));
        assert!(!IRQ_STORM_LINE.matches(&line(10_001, 1)));
        assert!(!IRQ_STORM_LINE.matches(&line(10_001, 10_002)));
    }

    #[test]
    fn frames_expectation_reads_the_free_and_total_counts() {
        let e = [Expect::Frames {
            min: 100,
            max: u64::MAX,
        }];
        assert!(check_output("frames: 150 free of 200\n", &e).is_ok());
        assert!(check_output("frames: 200 free of 200\n", &e).is_ok());
        assert!(check_output("frames: 99 free of 200\n", &e).is_err());
        // Plus de trames libres que de trames : incohérent.
        assert!(check_output("frames: 201 free of 200\n", &e).is_err());
        assert!(check_output("frames: 150 free\n", &e).is_err());
        assert!(check_output("frames: 150 free of x\n", &e).is_err());
        let err = check_output("rien\n", &e).unwrap_err();
        assert!(err.contains("frames: <n> free of <m>"), "{err}");
    }

    #[test]
    fn boot_scenario_requires_the_frame_count() {
        let boot = named("boot");
        let missing = BOOT_OUT.replace(
            "frames: 61000 free of 61000\ndma: 16 MiB at 0x1000000\nheap: ok\n",
            "",
        );
        let err = verdict(&boot, &missing, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains("frames:"), "{err}");
        // Moins de trames que la moitié de la machine : refusé.
        let few = BOOT_OUT.replace("61000 free of 61000", "100 free of 100");
        assert!(verdict(&boot, &few, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    #[test]
    fn boot_scenario_requires_the_caps_self_test_after_the_timer() {
        let boot = named("boot");
        let missing = BOOT_OUT.replace("caps: ok\n", "");
        let err = verdict(&boot, &missing, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains(CAPS_OK), "{err}");
        let early = missing.replace("timer: 10 ticks", "caps: ok\ntimer: 10 ticks");
        assert!(verdict(&boot, &early, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    #[test]
    fn boot_scenario_requires_the_ring_3_self_test_after_the_cpu_line() {
        for name in ["boot", "big-memory"] {
            let s = named(name);
            assert!(s.expects.contains(&contains(ENTRY_OK)), "{name}");
        }
        let boot = named("boot");
        let missing = BOOT_OUT.replace("entry: ok\n", "");
        let err = verdict(&boot, &missing, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains(ENTRY_OK), "{err}");
        let early = missing.replace("caps: ok\n", "entry: ok\ncaps: ok\n");
        assert!(verdict(&boot, &early, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    #[test]
    fn a_forbidden_text_names_the_line_that_carries_it() {
        let boot = named("boot");
        let out = BOOT_OUT.replace("tls: ok\n", "tls: FAILED\n");
        let err = verdict(&boot, &out, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.ends_with("(ligne « tls: FAILED »)"), "{err}");
    }

    #[test]
    fn boot_and_kpti_scenarios_require_init_to_run_after_the_ring_3_self_test() {
        for name in ["boot", "big-memory", "kpti-on", "kpti-nopcid", "kpti-off"] {
            let s = named(name);
            assert!(s.expects.contains(&contains(INIT_ENTERED)), "{name}");
            assert!(s.expects.contains(&contains(INIT_HELLO)), "{name}");
        }
        let boot = named("boot");
        for line in ["user: init entered at 120 ms\n", "init: started\n"] {
            let missing = BOOT_OUT.replace(line, "");
            assert!(verdict(&boot, &missing, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        }
        let early = BOOT_OUT
            .replace("init: started\n", "")
            .replace("caps: ok\n", "caps: ok\ninit: started\n");
        assert!(verdict(&boot, &early, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    #[test]
    fn iommu_scenarios_put_the_unit_first_and_need_the_kernel_line_before_init() {
        let on = named("iommu");
        assert!(
            on.devices[0].starts_with("intel-iommu,"),
            "{:?}",
            on.devices
        );
        assert!(on.devices[1..].iter().all(|d| d.starts_with("edu,")));
        assert_eq!(on.machine, "kernel-irqchip=split");
        assert_eq!(on.expects[0], contains(IOMMU_ON));
        assert_eq!(on.expects[1], contains(IOMMU_REMAPPED));
        assert_eq!(on.expects[2], contains(INIT_ENTERED));
        assert!(
            on.expects
                .contains(&contains("iommu: blocked write by 00:"))
        );
        let none = named("iommu-none");
        assert!(none.devices.iter().all(|d| !d.starts_with("intel-iommu")));
        assert_eq!(none.expects[0], contains(IOMMU_NONE));
        assert!(none.expects.contains(&contains(
            "edu: write outside its window landed, DMA not confined"
        )));
        // Blocs DMA hors de l'arène (0.19.0, W2), avec et sans IOMMU.
        for s in [&on, &none] {
            assert!(s.expects.contains(&contains(DMA_BLOCK_COPIED)));
            assert!(s.expects.contains(&contains(DMA_BLOCK_REFUSED)));
        }
        // Un DMA hors de la page qui arrive en mémoire fait échouer `iommu`.
        let out = format!(
            "{IOMMU_ON}\nuser: init entered at 1 ms\nedu: found at 00:03.0, one page of the arena attached\n\
             edu: 64 bytes copied into its window and back\n\
             edu: write outside its window landed, DMA not confined\n{ALL_PASSED}\n"
        );
        assert!(verdict(&on, &out, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    #[test]
    fn boot_scenario_requires_the_dma_arena_line_after_the_frames() {
        let boot = named("boot");
        let missing = BOOT_OUT.replace("dma: 16 MiB at 0x1000000\n", "");
        let err = verdict(&boot, &missing, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains(DMA_LINE), "{err}");
        let early = missing.replace("frames:", "dma: 16 MiB at 0x1000000\nframes:");
        assert!(verdict(&boot, &early, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        // Sans arène, `boot` échoue ; les cartes réduites l'exigent absente.
        let none = BOOT_OUT.replace("dma: 16 MiB at 0x1000000", DMA_NONE);
        assert!(verdict(&boot, &none, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        for name in ["truncate", "unmapped"] {
            let s = named(name);
            assert!(s.expects.contains(&contains(DMA_NONE)), "{name}");
            assert!(s.forbids.contains(&DMA_LINE), "{name}");
            assert!(
                s.expects.contains(&contains(DEVICES_MAP_INCOMPLETE)),
                "{name}"
            );
        }
        // Une machine complète a sa racine des périphériques.
        for name in ["boot", "big-memory"] {
            assert!(named(name).forbids.contains(&DEVICES_NONE), "{name}");
        }
        // À 8 Gio aussi : l'arène, puis l'autotest des objets et des comptes.
        let big = named("big-memory");
        assert!(big.expects.contains(&contains(DMA_LINE)));
        assert!(big.expects.contains(&contains(CAPS_OK)));
    }

    #[test]
    fn boot_scenario_requires_the_heap_self_test() {
        let boot = named("boot");
        assert!(verdict(&boot, BOOT_OUT, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        let missing = BOOT_OUT.replace("heap: ok\n", "");
        let err = verdict(&boot, &missing, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains("heap: ok"), "{err}");
        // Avant la ligne des trames : hors d'ordre.
        let early = missing.replace("frames:", "heap: ok\nframes:");
        assert!(verdict(&boot, &early, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        for name in ["truncate", "unmapped"] {
            let s = named(name);
            assert!(s.expects.contains(&contains(HEAP_OK)), "{name}");
        }
    }

    #[test]
    fn quota_exhaust_scenario_needs_a_plausible_count_and_intact_frames() {
        let s = named("quota-exhaust");
        assert_eq!(s.kernel_features, ["selftest-quota"]);
        let line = |n: u64, end: &str| format!("quota: exhausted at {n}{end}\n");
        let cost = "cost: object 20 ns, lookup 2 ns, destroy 3 ns per handle\n";
        let reserve = |n: u64| format!("quota: kernel reserve {n} frames kept\n");
        let kept = reserve(QUOTA_MIN_RESERVE);
        let out = |l: &str| {
            BOOT_OUT.replace(
                "caps: ok\n",
                &format!("caps: ok\n{cost}{}{l}", reserve(QUOTA_MIN_RESERVE)),
            )
        };
        let ok = out(&line(QUOTA_MIN_PAGES, " pages, frames intact"));
        assert!(verdict(&s, &ok, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        // Réserve trop petite (mise à 0 dans le noyau), ou ligne absente.
        let small = ok.replace(&kept, &reserve(QUOTA_MIN_RESERVE - 1));
        assert!(verdict(&s, &small, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        let zero = ok.replace(&kept, &reserve(0));
        assert!(verdict(&s, &zero, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        let none = ok.replace(&kept, "");
        assert!(verdict(&s, &none, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        // Trop tôt (l'allocateur a manqué avant le quota) : refusé.
        let early = out(&line(QUOTA_MIN_PAGES - 1, " pages, frames intact"));
        assert!(verdict(&s, &early, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        // Trames non revenues : la ligne ne finit pas comme attendu.
        let lost = out(&line(QUOTA_MIN_PAGES, " pages, 3 frames lost"));
        assert!(verdict(&s, &lost, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        // Ligne absente, ou mesures absentes : refusé.
        assert!(verdict(&s, BOOT_OUT, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        let blind = ok.replace(cost, "");
        assert!(verdict(&s, &blind, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    #[test]
    fn costs_are_bounded_under_kvm_and_only_reported_without_it() {
        let s = named("quota-exhaust");
        let out = |c: &str, l: &str, d: &str| {
            format!("caps: ok\ncost: object {c} ns, lookup {l} ns, destroy {d} ns per handle\n")
        };
        assert!(check_costs(&s, &out("20", "2", "3"), true).is_ok());
        assert!(check_costs(&s, &out("60", "20", "30"), true).is_ok());
        for bad in [
            out("61", "2", "3"),
            out("20", "21", "3"),
            out("20", "2", "31"),
        ] {
            assert!(check_costs(&s, &bad, true).is_err(), "{bad}");
        }
        assert!(check_costs(&s, &out("x", "2", "3"), true).is_err());
        assert!(check_costs(&s, "caps: ok\n", true).is_err());
        // Sans KVM : rapportées seulement.
        assert!(check_costs(&s, &out("5000", "90", "400"), false).is_ok());
        // Un scénario sans ligne de coûts n'est pas concerné.
        assert!(check_costs(&named("boot"), "caps: ok\n", true).is_ok());
    }

    #[test]
    fn oom_scenario_exhausts_the_frames_then_gets_them_back() {
        let s = named("oom");
        assert_eq!(s.kernel_features, ["selftest-oom"]);
        assert_eq!(s.exit_code, Some(EXIT_SUCCESS));
        let out = BOOT_OUT.replace(
            "heap: ok\n",
            "heap: ok\noom: 61000 frames allocated, then refused\noom: all frames returned\n",
        );
        assert!(verdict(&s, &out, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        // Le refus seul ne suffit pas : tout doit revenir.
        let kept = out.replace("oom: all frames returned\n", "");
        assert!(verdict(&s, &kept, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        // Un épuisement trop tôt (trames perdues) : refusé.
        let early = out.replace("61000 frames", "12 frames");
        assert!(verdict(&s, &early, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        // Une panique d'allocation n'est pas un refus propre.
        let panicked = out.replace(
            "oom: all frames returned\n",
            "panic: memory allocation of 8192 bytes failed\n",
        );
        assert!(verdict(&s, &panicked, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
    }

    #[test]
    fn heap_guard_scenario_hits_the_heap_limit_with_frames_left() {
        let s = named("heap-guard");
        assert_eq!(s.kernel_features, ["selftest-heap-guard"]);
        assert_eq!(s.exit_code, Some(EXIT_SUCCESS));
        let out = BOOT_OUT.replace(
            "heap: ok\n",
            "heap: ok\nheap-guard: refused after 15 MiB, 59000 frames still free\n\
             heap-guard: all pages returned\n",
        );
        assert!(verdict(&s, &out, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        // Refus bien avant la borne de 16 Mio : ce n'est pas la borne.
        let early = out.replace("after 15 MiB", "after 3 MiB");
        assert!(verdict(&s, &early, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        let kept = out.replace("heap-guard: all pages returned\n", "");
        assert!(verdict(&s, &kept, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    #[test]
    fn check_output_requires_order() {
        let e = [contains("a"), contains("b")];
        assert!(check_output("a\nb\n", &e).is_ok());
        assert!(check_output("b\na\n", &e).is_err());
    }

    #[test]
    fn a_group_in_any_order_takes_its_lines_as_they_come() {
        let e = [
            contains("start"),
            Expect::AnyOrder(vec![contains("a"), contains("b")]),
            contains("end"),
        ];
        assert!(check_output("start\na\nb\nend\n", &e).is_ok());
        assert!(check_output("start\nb\nx\na\nend\n", &e).is_ok());
        // Le groupe ne commence qu'après ce qui le précède, et la suite
        // n'est cherchée qu'après son dernier membre.
        assert!(check_output("a\nstart\nb\nend\n", &e).is_err());
        assert!(check_output("start\na\nend\nb\n", &e).is_err());
        // Un membre manquant est nommé, lui seul.
        let err = check_output("start\nb\nend\n", &e).unwrap_err();
        assert!(err.contains("« a »") && !err.contains("« b »"), "{err}");
        // Une ligne ne satisfait qu'un membre : deux attentes pareilles
        // veulent deux lignes.
        let twice = [Expect::AnyOrder(vec![contains("a"), contains("a")])];
        assert!(check_output("a\n", &twice).is_err());
        assert!(check_output("a\na\n", &twice).is_ok());
    }

    #[test]
    fn the_monitor_follows_a_group_in_any_order() {
        let mut s = scenarios("1.2.3").remove(0);
        s.expects = vec![
            Expect::AnyOrder(vec![contains("a"), contains("b")]),
            contains("end"),
        ];
        s.forbids = vec![];
        s.exit_code = None;
        let mut monitor = Monitor::new(&s);
        for line in ["b", "end", "a"] {
            assert_eq!(monitor.line(line), Watch::Continue, "{line}");
        }
        assert_eq!(monitor.line("end"), Watch::StopAfter(GRACE));
    }

    #[test]
    fn the_kernel_variant_line_is_required_and_the_wrong_one_forbidden() {
        // `boot` : noyau de développement, la ligne suit la bannière.
        let boot = named("boot");
        assert!(matches!(&boot.expects[2], Expect::Contains(t) if t == KERNEL_DEVELOPMENT));
        // Les scénarios du noyau livré exigent l'autre et interdisent
        // celle-ci, où qu'elle soit.
        for name in ["dist-boot", "dist-checks", "service-log"] {
            let s = named(name);
            assert!(
                matches!(&s.expects[1], Expect::Contains(t) if t == KERNEL_SHIPPED),
                "{name}"
            );
            assert!(s.forbids.contains(&KERNEL_DEVELOPMENT), "{name}");
        }
    }

    #[test]
    fn check_output_names_the_missing_expectation() {
        let err = check_output("a\n", &[contains("a"), contains("introuvable")]).unwrap_err();
        assert!(err.contains("introuvable"), "{err}");
    }

    #[test]
    fn usable_mib_checks_bounds() {
        let e = [Expect::UsableMib { min: 128, max: 256 }];
        assert!(check_output("memory: 240 MiB usable\n", &e).is_ok());
        assert!(check_output("memory: 64 MiB usable\n", &e).is_err());
        assert!(check_output("memory: 300 MiB usable\n", &e).is_err());
        assert!(check_output("rien\n", &e).is_err());
    }

    #[test]
    fn unexpected_panic_fails() {
        let boot = &scenarios("0.1.0")[0];
        let out = "silex 0.1.0\npanic: x\n";
        assert!(has_unexpected_panic(out, &boot.expects));
        assert!(verdict(boot, out, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    #[test]
    fn expected_panic_is_not_unexpected() {
        let panic = scenarios("0.1.0")
            .into_iter()
            .find(|s| s.name == "panic")
            .unwrap();
        assert!(!has_unexpected_panic("panic: selftest\n", &panic.expects));
    }

    /// Les nombres de scénarios et de variantes écrits dans le README et le
    /// guide de l'administrateur viennent d'une seule source, `scenarios()`
    /// (27 constructions littérales, 5 par `fault_scenario`, 4 par
    /// `testos_started`, 3 par `reconnect` : 39 en tout dont 1 lent) :
    /// un scénario ajouté sans mettre les documents à jour fait échouer ce
    /// test.
    #[test]
    fn documented_counts_come_from_the_suite() {
        let all = scenarios("0.0.0");
        let normal: Vec<Scenario> = all.iter().filter(|s| !s.slow).cloned().collect();
        // Aucun scénario lent depuis le départ de `watchdog` dans Galet.
        assert_eq!(normal.len(), all.len());
        let n = normal.len();
        let v = variants(&normal).len();
        let readme = include_str!("../../README.md");
        let admin = include_str!("../../docs/manual/admin.html");
        for (doc, text) in [
            (readme, format!("{n} scénarios QEMU")),
            (admin, format!("{n} scénarios, 32 à la fois au plus\n")),
            (admin, format!("{v} variantes compilées (")),
            (
                admin,
                format!("<samp>{v} variantes compilées</samp> pour toute la suite"),
            ),
        ] {
            assert!(doc.contains(&text), "« {text} » absent");
        }
    }

    #[test]
    fn scenarios_embed_the_version() {
        let s = scenarios("9.9.9");
        assert!(matches!(&s[0].expects[0], Expect::Contains(t) if t == TEST_KERNEL_LINE));
        assert!(matches!(&s[0].expects[1], Expect::Contains(t) if t == "silex 9.9.9"));
    }

    #[test]
    fn verdict_requires_the_expected_exit_code() {
        let boot = &scenarios("1.2.3")[0];
        let out = "boot: test kernel\nsilex 1.2.3\nkernel: development (debug system calls present)\nmemory: 200 MiB usable\npaging: lower half unmapped\npaging: physmap aliases checked (21 pages)\npaging: physmap excludes non-RAM (0xa0000 unmapped)\npaging: usable regions mapped\nbootimg: 1 file, init 10256 bytes\ntime: utc 1796722784\nframes: 61000 free of 61000\ndma: 16 MiB at 0x1000000\nheap: ok\ntraps: ok\nioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)\ntsc: 3687 MHz, measured\napic: x2apic, timer 100 Hz\ntimer: 10 ticks\nsmp: 1 cpu online\nacpi: 9 tables copied for init (9464 bytes)\ndmesg: readable by init at index 8 (64 KiB)\nframebuffer: 1280x800, stride 1280, bgr at index 4\ndevices: ECAM 0xe0000000-0xf0000000 derivable (1 range), 2 reserved firmware ranges refused\ncaps: ok\ncpu: smep smap umip, xsave 832 bytes\ncpu: kpti off (rdcl_no)\nspec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune\nentry: ok\npcid: off\nuser: init entered at 120 ms\ninit: started\ninit: kept 0 start capabilities, closed 10\npcid: page removed while inactive unreadable after reload\nfault: faulty child killed alone, dead with vector 14 at its address\nsched: alternated 3 times\ntls: ok\nfpu: ok\nclock: utc 1796722784\nwait: deadline never early, waiters woken in order, thread ends notified\nidle: timer interrupts taken while the core rested\nfutex: 2 woken by one wake, refusals and deadline checked\nlazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces\nbig: 600-page seal resumed on WouldBlock, its death served in bounded steps\nresched: a lower band woke init, which ran before the caller resumed\ntree: kill took the subtree, granted handles used, a self-kill never resumed\norphan: a computing grandchild killed its parent, its loaded state forgotten at its end\nreap: a killed child died while another computed alone\ncalls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused\nping: sending 1\npong: received 1, replying 2\nping: received 2\ntransfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved\nsurface: one page shared by handle, read-only for the receiver, written by one and read live by the other\ndeath: server died holding 1 call (peer closed), 2 queued calls kept\ndestroy: 2 queued callers closed, 2 queued receivers refused\nmulti: 3 receivers served 30 calls\nnotify: interrupt woke server\ntimeout: ok\npeer: closed ok\nrevoke: 4 handles closed (1 queued), 1 queued call cancelled\nfast: 398 of 400 switches direct\nfast: 400 of 400 switches direct while a teardown had 23 steps left\nwindow: buffer outside its window refused\nuaf: last endpoint handle moved to a dying receiver, record held by the waiting caller\nlend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back\nsmp: 1 cpus serve threads\nspeedup: 1 threads ran a computation 100 hundredths as fast as one\nsmp: 20 passes of 2 threads x 20000 increments under a futex lock, none lost (0 waits)\nsmp: clock page never backwards over 10000 handoffs between two threads\nsmp: page unmapped while another thread read it: clean fault at its address, no stale read\nsmp: a process killed while its 1 threads computed ended, killed\nfault: exact instruction checked, unknown status pages refused\nfault: probe killed (page fault at 0x0)\nfault: probe killed (stack overflow at 0x503ffffff8)\nfault: probe killed (kernel read at 0xffffffff80000000, protection)\nfault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted\nvm: 100 MiB mapped, first and last page touched\nabi: hostile arguments refused\nacpi-ro: 9 tables copied, MADT local APIC at 0xfee00000, writable map refused\ndmesg-ro: 4000 bytes of kernel log read at index 8, live, writable map refused\nframebuffer-rw: 1280x800, first and last pixels written and read back\ninit: all checks passed\npcid: 1 reloads after an inactive unmap, all flushed\nphysmap: 2 large pages split by seals, 2 kernel frames\n";
        assert!(verdict(boot, out, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        assert!(verdict(boot, out, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
        assert!(verdict(boot, out, &RunEnd::TimedOut, &[]).is_err());
    }

    fn named(name: &str) -> Scenario {
        scenarios("1.2.3")
            .into_iter()
            .find(|s| s.name == name)
            .unwrap()
    }

    /// Relecture de 0.34.0 : le contrôle de vitesse de `heap-scale`
    /// (médianes contre le tas de 0.29.0) échouait une fois sur dix sur le
    /// tas de 5c86716 lui-même. Il ne mesure qu'exécuté seul.
    #[test]
    fn heap_scale_runs_alone() {
        for name in ["heap-scale", "heap-scale-smp4"] {
            assert!(named(name).serial, "{name} : exécuté seul");
        }
    }

    /// Jalon 1.8 : `boot` compte son seul processeur juste après la
    /// minuterie ; ses variantes à 4 et 8 processeurs exigent tout ce
    /// qu'exige `boot`, et leur compte.
    #[test]
    fn boot_counts_its_processors_right_after_the_timer() {
        let boot = named("boot");
        assert!(boot.smp.is_empty());
        let timer = |s: &Scenario| {
            s.expects
                .iter()
                .position(|e| *e == contains(TIMER_OK))
                .unwrap()
        };
        assert_eq!(boot.expects[timer(&boot) + 1], contains(SMP_ONE));
        for (name, smp, line) in [
            ("boot-smp2", "2", "smp: 2 cpus online, tsc skew < "),
            ("boot-smp4", "4", "smp: 4 cpus online, tsc skew < "),
            ("boot-smp8", "8", "smp: 8 cpus online, tsc skew < "),
        ] {
            let s = named(name);
            assert_eq!(s.smp, smp, "{name}");
            assert!(s.serial, "{name} : accélération exigée, exécuté seul");
            assert_eq!(s.expects[timer(&s) + 1], contains(line), "{name}");
            assert_eq!(s.expects.len(), boot.expects.len() + 1, "{name}");
            assert!(s.forbids.contains(&SMP_NOT_STARTED), "{name}");
            let mut rest = s.expects.clone();
            // 0.25.0 : la pile de chaque autre cœur, mesurée.
            assert!(
                matches!(rest.pop(), Some(Expect::AllOf(v)) if v[0] == "stack: cpu 1 "),
                "{name}"
            );
            rest.remove(timer(&s) + 1);
            let mut reference = boot.expects.clone();
            reference.remove(timer(&boot) + 1);
            smp_on(&mut reference, smp, true);
            assert_eq!(rest, reference, "{name}");
        }
    }

    /// Sans page basse libre, le noyau reste sur un processeur, le dit, et
    /// le reste du démarrage passe ; un processeur démarré quand même
    /// (`cpus online`) fait échouer le scénario.
    #[test]
    fn no_trampoline_stays_on_one_processor_and_says_why() {
        let s = named("no-trampoline");
        assert_eq!(s.smp, "4");
        assert_eq!(s.kernel_features, ["selftest-no-low-memory"]);
        let ok = "smp: no low memory for the trampoline, staying on 1 cpu\n\
                  smp: 1 cpu online\ninit: all checks passed\n";
        assert!(check_output(ok, &s.expects).is_ok());
        let silent = "smp: 1 cpu online\ninit: all checks passed\n";
        assert!(check_output(silent, &s.expects).is_err());
        assert!(s.forbids.contains(&"cpus online"));
        assert!(s.forbids.contains(&"panic:"));
    }

    /// L'archive `dist` ne doit jamais démarrer en échec : son `init` de
    /// test (`init exited`), une marque de noyau de test, une vérification
    /// échouée ou une panique font échouer `dist-boot` ; le repos annoncé le fait
    /// réussir.
    #[test]
    fn dist_boot_runs_the_dist_kernel_and_ends_resting() {
        let s = named("dist-boot");
        assert_eq!(s.kernel_image, KernelImage::Dist);
        assert!(s.kernel_features.is_empty() && s.boot_features.is_empty());
        assert!(
            variants(std::slice::from_ref(&s)).contains(&Variant::new(Package::DistKernel, &[]))
        );
        assert!(!variants(std::slice::from_ref(&s)).contains(&Variant::new(Package::Kernel, &[])));
        let ok = "silex 1.2.3\nkernel: shipped (no development system calls)\ndmesg: readable by init at index 8 (64 KiB)\ncaps: ok\n\
                  entry: ok\nuser: init entered at 80 ms\ninit: started\n\
                  screen: handed to a service\n\
                  kernel: idle, every thread waiting without deadline\n\
                  (qemu) screendump x.ppm\n(qemu) print /d 6*7*10101\n424242\n";
        assert!(verdict(&s, ok, &RunEnd::Matched, &[]).is_ok());
        // 0.6.21 : le journal remis à `init` est exigé.
        let unread = ok.replace("dmesg: readable by init at index 8 (64 KiB)\n", "");
        assert!(verdict(&s, &unread, &RunEnd::Matched, &[]).is_err());
        // 0.6.19 : l'écran est capturé au repos puis comparé aux lignes
        // du noyau et à la ligne d'état d'`init` ; sans capture finie, ou
        // si le noyau n'a pas rendu l'écran, échec.
        assert_eq!(
            s.screen,
            Some(ScreenCheck {
                after: KERNEL_IDLE,
                kind: ScreenKind::BootThenStatus(DIST_STATUS),
                release: "",
            })
        );
        assert!(s.uses_monitor());
        let capture = s.inputs_with_capture(std::path::Path::new("/t/esp/dist-boot.ppm"));
        assert_eq!(capture.len(), 1);
        assert_eq!(capture[0].trigger, KERNEL_IDLE);
        assert_eq!(
            capture[0].text,
            "\x01cscreendump /t/esp/dist-boot.ppm\nprint /d 6*7*10101\n\x01c"
        );
        // 0.7.13 : `init` parle par son journal de service ; muet, échec.
        for missing in [
            "init: started\n",
            "screen: handed to a service\n",
            "424242\n",
        ] {
            let out = ok.replace(missing, "");
            assert!(
                verdict(&s, &out, &RunEnd::Matched, &[]).is_err(),
                "{missing}"
            );
        }
        let test_init = "silex 1.2.3\ncaps: ok\nentry: ok\nuser: init entered at 80 ms\n\
                         kernel: init exited (code 0xffffff01)\n";
        assert!(verdict(&s, test_init, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
        for bad in [
            "boot: test kernel\n",
            "init: check status failed\n",
            "panic: x\n",
            "kernel: init exited (code 0xd1570005)\n",
        ] {
            let out = format!("{bad}{ok}");
            assert!(verdict(&s, &out, &RunEnd::Matched, &[]).is_err(), "{bad}");
        }
        // Sans le repos annoncé : échec.
        let unfinished = "silex 1.2.3\ncaps: ok\nentry: ok\nuser: init entered at 80 ms\n";
        assert!(verdict(&s, unfinished, &RunEnd::TimedOut, &[]).is_err());
    }

    /// `dist-checks` : noyau de `dist`, `init` de `dist` fini en code 0 après
    /// ses vérifications ; le repos annoncé pendant l'attente à échéance
    /// des vérifications le fait échouer (la ligne ne vient qu'une fois :
    /// `dist-boot` ne peut pas voir qu'elle est venue trop tôt).
    #[test]
    fn dist_checks_ends_in_success_without_announcing_rest() {
        let s = named("dist-checks");
        assert_eq!(s.kernel_image, KernelImage::DistChecks);
        assert_eq!(
            variants(std::slice::from_ref(&s)),
            variants(std::slice::from_ref(&named("dist-boot")))
        );
        let ok = "silex 1.2.3\nkernel: shipped (no development system calls)\ncaps: ok\nentry: ok\nuser: init entered at 80 ms\n\
                  init: started\ninit: all checks passed\n";
        assert!(verdict(&s, ok, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        // 0.7.13 : un `init` muet dans un noyau livré est un échec.
        let mute = ok.replace("init: started\n", "");
        assert!(verdict(&s, &mute, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        let early = format!("{ok}kernel: idle, every thread waiting without deadline\n");
        assert!(verdict(&s, &early, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        let failed = format!("{ok}kernel: init exited (code 0xd1570005)\n");
        assert!(verdict(&s, &failed, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
    }

    #[test]
    fn all_of_needs_every_text_on_one_line() {
        let e = [Expect::AllOf(vec!["a".to_string(), "b".to_string()])];
        assert!(check_output("x a b y\n", &e).is_ok());
        assert!(check_output("a\nb\n", &e).is_err());
        assert!(
            check_output("a\n", &e)
                .unwrap_err()
                .contains("« a » et « b »")
        );
    }

    fn variant(package: Package, features: &[&'static str]) -> Variant {
        Variant::new(package, features)
    }

    #[test]
    fn a_variant_is_a_package_and_its_sorted_features_without_duplicates() {
        assert_eq!(
            variant(
                Package::Boot,
                &["selftest-outside-physmap", "selftest", "selftest"]
            ),
            Variant {
                package: Package::Boot,
                features: vec!["selftest", "selftest-outside-physmap"],
            }
        );
    }

    #[test]
    fn the_boot_scenario_needs_the_plain_loader_and_kernel_only() {
        assert_eq!(
            variants(&[named("boot")]),
            [variant(Package::Kernel, &[]), variant(Package::Boot, &[])]
        );
    }

    #[test]
    fn each_scenario_adds_the_variants_it_uses_once() {
        let selected = [
            named("boot"),
            named("panic"),
            named("truncate"),
            named("unmapped"),
            named("oom"),
        ];
        assert_eq!(
            variants(&selected),
            [
                variant(Package::Kernel, &[]),
                variant(Package::Kernel, &["selftest-oom"]),
                variant(Package::Kernel, &["selftest-panic"]),
                variant(Package::Boot, &[]),
                variant(Package::Boot, &["selftest-truncate"]),
                variant(Package::Boot, &["selftest-unmapped"]),
            ]
        );
    }

    #[test]
    fn a_variant_no_selected_scenario_uses_is_not_built() {
        assert!(variants(&[]).is_empty());
        assert_eq!(
            variants(&[named("acpi-reserved")]),
            [
                variant(Package::Kernel, &[]),
                variant(Package::Boot, &["selftest-acpi-reserved"])
            ]
        );
    }

    /// Seconde relecture de 0.39.0 : pas de vert à vide.
    #[test]
    fn what_needs_fine_deadlines_is_skipped_only_where_they_cannot_exist() {
        let refused = |name: &str| {
            format!(
                "qemu-system-x86_64: warning: host doesn't support requested feature: \
                 CPUID[eax=80000007h].EDX.{name} [bit 8]\n"
            )
        };
        assert!(no_fine_deadlines(false, "").unwrap().contains("sans KVM"));
        let why = no_fine_deadlines(true, &refused("invtsc")).unwrap();
        assert!(why.contains("TSC invariant"));
        let why = no_fine_deadlines(true, &refused("arat")).unwrap();
        assert!(why.contains("ARAT"));
        // Un autre refus (vu en CI), ou une panne de QEMU, ne saute rien.
        assert_eq!(no_fine_deadlines(true, &refused("bhi-ctrl")), None);
        assert_eq!(no_fine_deadlines(true, "qemu: invalid +invtsc"), None);
        let all = scenarios("1.2.3");
        let skipped: Vec<_> = (all.iter().filter(|s| needs_fine_deadlines(s)))
            .map(|s| s.name)
            .collect();
        assert_eq!(skipped, ["timer-faults", "deadline-held"]);
    }

    #[test]
    fn time_limits_are_not_judged_on_a_virtual_host() {
        let passed = "deadline-lag: lost 0 of 9\ndeadline-lag: 2 time limits passed\n";
        assert!(time_limits(passed, false).is_err());
        assert!(
            time_limits(passed, true)
                .unwrap()
                .unwrap()
                .contains("non jugées")
        );
        let kept = "deadline-lag: every time limit kept\n";
        assert_eq!(time_limits(kept, false), Ok(None));
    }

    #[test]
    fn a_deadline_scenario_that_tried_nothing_says_so_or_fails() {
        let served = "deadline-lag: served by the tick, as this machine requires\n";
        assert!(coarse_note(served).unwrap().contains("non essayées"));
        assert_eq!(
            coarse_note("deadline-lag: fine deadlines on every cpu\n"),
            None
        );
        let all = scenarios("1.2.3");
        let held = all.iter().find(|s| s.name == "deadline-held").unwrap();
        let wanted = format!("{:?}", held.expects);
        assert!(wanted.contains("core held 10 times before arming"));
        assert!(wanted.contains("core held 10 times before its count was written"));
        let faults = all.iter().find(|s| s.name == "timer-faults").unwrap();
        let wanted = format!("{:?}", faults.expects);
        assert!(wanted.contains("cpu 2 loses its timer once"));
        assert!(wanted.contains("cpu 3 silent after 10 wake-ups"));
    }

    #[test]
    fn the_whole_suite_builds_each_distinct_variant_once() {
        let all = variants(&scenarios("1.2.3"));
        let count = |package| all.iter().filter(|v| v.package == package).count();
        assert_eq!(count(Package::Kernel), 63);
        assert_eq!(count(Package::Boot), 8);
    }

    #[test]
    fn scenarios_are_the_known_ones() {
        let names: Vec<_> = scenarios("1.2.3").iter().map(|s| s.name).collect();
        assert_eq!(
            names,
            [
                "boot",
                "panic",
                "panic-smp4",
                "panic-smp4-other",
                "stack-overflow-cpu",
                "stack-overflow-ist",
                "lowhalf",
                "truncate",
                "unmapped",
                "oom",
                "quota-exhaust",
                "quota-exhaust-iommu",
                "heap-guard",
                "page-fault",
                "divide-error",
                "stack-overflow",
                "interrupt-17",
                "early-vector-32",
                "ioapic-unmasked",
                "no-x2apic",
                "no-smap",
                "no-xsave",
                "invalid-init",
                "corrupt-boot-image",
                "bootimg-over-bootinfo",
                "bootimg-over-tables",
                "kpti-on",
                "kpti-nopcid",
                "kpti-off",
                "smep",
                "smap",
                "exec-alias",
                "seal-alias",
                "acpi-reserved",
                "acpi-skip",
                "acpi-usable",
                "tick-wall",
                "budget",
                "budget-kpti",
                "nmi-user",
                "nmi-user-kpti",
                "nmi-user-ibrs",
                "spec-ibrs",
                "spec-ibrs-hw",
                "irq-storm",
                "screen-panic",
                "quiet-screen-panic",
                "screen-panic-late",
                "bad-pixel-format",
                "no-framebuffer",
                "early-trace",
                "handoff-marks",
                "screen-high",
                "screen-reserved",
                "display-regions",
                "display-over-screen",
                "display-table",
                "display-recorded",
                "screen-fault",
                "tick-stolen",
                "no-tick",
                "diag-panic",
                "diag-panic-early",
                "diag-rest",
                "dmesg",
                "dmesg-panic",
                "bench",
                "bench-kpti",
                "bench-flat",
                "ipc-bench",
                "ipc-bench-kpti",
                "bench-regression",
                "bench-trace",
                "bench-trace-kpti",
                "budget-flat",
                "big-memory",
                "dist-boot",
                "services",
                "restart-limit",
                "start-failed",
                "supervisor-death",
                "ioports",
                "irq-line",
                "irq-line-remapped",
                "irq-line-level-remapped",
                "irq-line-smp4",
                "irq-line-level",
                "keyboard-probe",
                "virtio-probe",
                "iommu",
                "iommu-smp4",
                "iommu-inherited-screen",
                "iommu-inherited-overlap",
                "iommu-none",
                "iommu-none-kpti",
                "iommu-none-smp4",
                "wall-clock",
                "image-outside",
                "heap-probe",
                "heap-tight",
                "heap-scale",
                "heap-scale-smp4",
                "start-caps",
                "abi-fuzz",
                "log-read",
                "stats",
                "stats-smp4",
                "call-deadline",
                "call-deadline-smp4",
                "deadline-lag",
                "deadline-lag-smp4",
                "deadline-no-arat",
                "deadline-no-invariant-tsc",
                "timer-faults",
                "deadline-held",
                "boot-entry",
                "boot-entry-give",
                "boot-entry-data",
                "device-window",
                "memory-revoke",
                "memory-revoke-smp4",
                "many-caps",
                "clock-page",
                "log-rate",
                "receive-tag",
                "spawn",
                "spawn-smp4",
                "shared-image",
                "shared-image-smp4",
                "service-log",
                "quiet-screen",
                "power-off",
                "power-off-stuck",
                "power-reboot",
                "power-reboot-fallback",
                "smbios",
                "smbios-v3",
                "smbios-absent",
                "smbios-refused",
                "dist-checks",
                "boot-smp2",
                "boot-smp4",
                "boot-smp8",
                "adverse-start",
                "no-nxe",
                "trial-deadline",
                "trial-frozen",
                "trial-panic",
                "trial-panic-silent",
                "trial-end",
                "boot-smp4-kpti",
                "no-trampoline",
            ]
        );
    }

    #[test]
    fn no_kernel_scenario_is_slow_or_has_its_own_timeout() {
        // Le seul scénario lent, `watchdog`, éprouvait le chargeur : il est
        // parti dans Galet.
        for s in scenarios("1.2.3") {
            assert!(!s.slow && s.timeout.is_none(), "{}", s.name);
        }
    }

    /// I3 : les lignes qui prouvent le chemin rapide par ses compteurs.
    #[test]
    fn the_fast_path_is_checked_by_its_counters() {
        assert!(IPC_DIRECT_LINE.matches("ipc: direct switches 200000 of 200000"));
        assert!(IPC_DIRECT_LINE.matches("ipc: direct switches 198000 of 200000"));
        // Chemin rapide coupé : aucune bascule directe.
        assert!(!IPC_DIRECT_LINE.matches("ipc: direct switches 0 of 200000"));
        assert!(!IPC_DIRECT_LINE.matches("ipc: direct switches 197999 of 200000"));
        let trace = |kind: &str, slow: u64| {
            format!("trace: {kind} 10000 passes ({slow} slow): entry 59.0 ns")
        };
        assert!(TRACE_CALL_LINE.matches(&trace("call", 21)));
        assert!(TRACE_CALL_LINE.matches(&trace("call", 100)));
        // Preuve du relecteur : chemin rapide coupé, 10 000 passages lents.
        assert!(!TRACE_CALL_LINE.matches(&trace("call", 10_000)));
        assert!(!TRACE_CALL_LINE.matches(&trace("call", 101)));
        assert!(TRACE_REPLY_RECEIVE_LINE.matches(&trace("reply_receive", 18)));
        assert!(!TRACE_REPLY_RECEIVE_LINE.matches(&trace("reply_receive", 10_000)));
        for name in ["ipc-bench", "ipc-bench-kpti"] {
            assert!(named(name).expects.contains(&IPC_DIRECT_LINE), "{name}");
        }
        let boot = named("boot");
        assert!(boot.expects.contains(&FAST_LINE));
        assert!(boot.expects.contains(&FAST_BUSY_LINE));
        assert!(FAST_LINE.matches("fast: 300 of 400 switches direct"));
        assert!(!FAST_LINE.matches("fast: 299 of 400 switches direct"));
        assert!(!FAST_LINE.matches("fast: 200 round trips switched directly"));
        let busy = |d: u64, left: u64| {
            format!("fast: {d} of 400 switches direct while a teardown had {left} steps left")
        };
        assert!(FAST_BUSY_LINE.matches(&busy(400, 1)));
        assert!(!FAST_BUSY_LINE.matches(&busy(0, 20)));
        assert!(!FAST_BUSY_LINE.matches(&busy(400, 0)));
        assert!(!FAST_BUSY_LINE.matches("fast: 400 of 400 switches direct"));
    }

    #[test]
    fn bench_scenarios_measure_a_message_round_trip_and_trace_its_cost() {
        assert!(BENCH_IPC_LINE.matches("bench: ipc round trip 1204 ns"));
        assert!(!BENCH_IPC_LINE.matches("bench: ipc round trip 0 ns"));
        assert!(!BENCH_IPC_LINE.matches(&format!(
            "bench: ipc round trip {} ns",
            BENCH_MAX_SWITCH_NS + 1
        )));
        for name in [
            "bench",
            "bench-kpti",
            "bench-flat",
            "bench-trace",
            "bench-trace-kpti",
        ] {
            let s = named(name);
            assert!(s.serial, "{name}");
            assert!(s.expects.contains(&BENCH_IPC_LINE), "{name}");
            let traced = name.starts_with("bench-trace");
            assert_eq!(s.kernel_features.contains(&"bench-trace"), traced, "{name}");
            let null = Expect::Contains("trace: null ".to_string());
            assert_eq!(s.expects.contains(&null), traced, "{name} null");
            for line in [TRACE_CALL_LINE, TRACE_REPLY_RECEIVE_LINE] {
                assert_eq!(s.expects.contains(&line), traced, "{name}");
            }
        }
        assert!(
            named("bench-trace-kpti")
                .kernel_features
                .contains(&"test-kpti-on")
        );
    }

    #[test]
    fn bench_lines_need_measures_within_their_bounds() {
        let line = |c: u64, t: u64, p: u64| {
            format!("bench: null call {c} ns, thread switch {t} ns, process switch {p} ns")
        };
        assert!(BENCH_LINE.matches(&line(93, 348, 609)));
        assert!(BENCH_LINE.matches(&line(BENCH_MAX_CALL_NS, 1, BENCH_MAX_SWITCH_NS)));
        for (c, t, p) in [(0, 348, 609), (93, 0, 609), (93, 348, 0), (100_001, 1, 1)] {
            assert!(!BENCH_LINE.matches(&line(c, t, p)), "{c} {t} {p}");
        }
        assert!(!BENCH_LINE.matches(&line(1, 1, BENCH_MAX_SWITCH_NS + 1)));
        let cost = "spec: cost ibpb absent, verw absent, cr3 61 ns, ibrs absent";
        assert!(SPEC_COST_LINE.matches(cost));
        assert!(
            !SPEC_COST_LINE.matches("spec: cost ibpb absent, verw absent, cr3 0 ns, ibrs absent")
        );
    }

    #[test]
    fn the_kernel_read_probe_must_fault_as_the_kpti_mode_requires() {
        let out = |mode: &str, how: &str| format!("cpu: kpti {mode}\n{KERNEL_PROBE}{how}\n");
        assert_eq!(
            kernel_probe_mismatch(&out("on (pcid)", "not present)")),
            None
        );
        assert_eq!(
            kernel_probe_mismatch(&out("off (forced)", "protection)")),
            None
        );
        assert!(kernel_probe_mismatch(&out("on (forced, pcid)", "protection)")).is_some());
        assert!(kernel_probe_mismatch(&out("off (rdcl_no)", "not present)")).is_some());
        assert!(kernel_probe_mismatch(&format!("{KERNEL_PROBE}protection)\n")).is_some());
        assert_eq!(kernel_probe_mismatch("cpu: kpti on (pcid)\n"), None);
        // Le verdict d'un scénario l'applique.
        let s = named("kpti-on");
        let ok = "x\n".repeat(3);
        let err = verdict(
            &s,
            &format!("{ok}{}", out("on (forced)", "protection)")),
            &RunEnd::Exited(EXIT_SUCCESS),
            &[],
        );
        assert!(err.is_err());
    }

    #[test]
    fn max_count_limits_how_often_a_text_appears() {
        let mut s = named("boot");
        s.max_count = &[("zz", 2)];
        let ok = "boot: test kernel\nsilex 1.2.3\nkernel: development (debug system calls present)\nmemory: 200 MiB usable\npaging: lower half unmapped\npaging: physmap aliases checked (21 pages)\npaging: physmap excludes non-RAM (0xa0000 unmapped)\npaging: usable regions mapped\nbootimg: 1 file, init 10256 bytes\ntime: utc 1796722784\nframes: 61000 free of 61000\ndma: 16 MiB at 0x1000000\nheap: ok\ntraps: ok\nioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)\ntsc: 3687 MHz, measured\napic: x2apic, timer 100 Hz\ntimer: 10 ticks\nsmp: 1 cpu online\nacpi: 9 tables copied for init (9464 bytes)\ndmesg: readable by init at index 8 (64 KiB)\nframebuffer: 1280x800, stride 1280, bgr at index 4\ndevices: ECAM 0xe0000000-0xf0000000 derivable (1 range), 2 reserved firmware ranges refused\ncaps: ok\ncpu: smep smap umip, xsave 832 bytes\ncpu: kpti off (rdcl_no)\nspec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune\nentry: ok\npcid: off\nuser: init entered at 120 ms\ninit: started\ninit: kept 0 start capabilities, closed 10\npcid: page removed while inactive unreadable after reload\nfault: faulty child killed alone, dead with vector 14 at its address\nsched: alternated 3 times\ntls: ok\nfpu: ok\nclock: utc 1796722784\nwait: deadline never early, waiters woken in order, thread ends notified\nidle: timer interrupts taken while the core rested\nfutex: 2 woken by one wake, refusals and deadline checked\nlazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces\nbig: 600-page seal resumed on WouldBlock, its death served in bounded steps\nresched: a lower band woke init, which ran before the caller resumed\ntree: kill took the subtree, granted handles used, a self-kill never resumed\norphan: a computing grandchild killed its parent, its loaded state forgotten at its end\nreap: a killed child died while another computed alone\ncalls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused\nping: sending 1\npong: received 1, replying 2\nping: received 2\ntransfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved\nsurface: one page shared by handle, read-only for the receiver, written by one and read live by the other\ndeath: server died holding 1 call (peer closed), 2 queued calls kept\ndestroy: 2 queued callers closed, 2 queued receivers refused\nmulti: 3 receivers served 30 calls\nnotify: interrupt woke server\ntimeout: ok\npeer: closed ok\nrevoke: 4 handles closed (1 queued), 1 queued call cancelled\nfast: 398 of 400 switches direct\nfast: 400 of 400 switches direct while a teardown had 23 steps left\nwindow: buffer outside its window refused\nuaf: last endpoint handle moved to a dying receiver, record held by the waiting caller\nlend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back\nsmp: 1 cpus serve threads\nspeedup: 1 threads ran a computation 100 hundredths as fast as one\nsmp: 20 passes of 2 threads x 20000 increments under a futex lock, none lost (0 waits)\nsmp: clock page never backwards over 10000 handoffs between two threads\nsmp: page unmapped while another thread read it: clean fault at its address, no stale read\nsmp: a process killed while its 1 threads computed ended, killed\nfault: exact instruction checked, unknown status pages refused\nfault: probe killed (page fault at 0x0)\nfault: probe killed (stack overflow at 0x503ffffff8)\nfault: probe killed (kernel read at 0xffffffff80000000, protection)\nfault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted\nvm: 100 MiB mapped, first and last page touched\nabi: hostile arguments refused\nacpi-ro: 9 tables copied, MADT local APIC at 0xfee00000, writable map refused\ndmesg-ro: 4000 bytes of kernel log read at index 8, live, writable map refused\nframebuffer-rw: 1280x800, first and last pixels written and read back\ninit: all checks passed\npcid: 1 reloads after an inactive unmap, all flushed\nphysmap: 2 large pages split by seals, 2 kernel frames\nzz\nzz\n";
        assert!(verdict(&s, ok, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        let three = ok.replace("zz\n", "zz\nzz\n");
        let err = verdict(&s, &three, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains("« zz »") && err.contains('2'), "{err}");
    }

    #[test]
    fn a_text_forbidden_before_an_input_may_only_follow_that_input() {
        let mut s = named("boot");
        s.expects = vec![contains("init: all checks passed")];
        s.forbids_before_input = &[("init: all checks passed", 1)];
        let out = "menu\nreturned\ninit: all checks passed\n";
        let sent_second = out.find("init: all checks passed").unwrap();
        // Après le second envoi : permis.
        assert!(verdict(&s, out, &RunEnd::Exited(EXIT_SUCCESS), &[5, sent_second]).is_ok());
        // Avant le second envoi (Silex parti sans lui) : refusé.
        let err = verdict(&s, out, &RunEnd::Exited(EXIT_SUCCESS), &[5, out.len()]).unwrap_err();
        assert!(
            err.contains("init: all checks passed") && err.contains("n° 1"),
            "{err}"
        );
        // Second texte jamais envoyé : toute la sortie compte.
        assert!(verdict(&s, out, &RunEnd::Exited(EXIT_SUCCESS), &[5]).is_err());
        assert!(verdict(&s, out, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    #[test]
    fn at_least_reads_the_number_right_after_the_text() {
        let e = [Expect::AtLeast {
            text: "holds ",
            min: 301,
        }];
        assert!(check_output("x holds 301 ids\n", &e).is_ok());
        assert!(check_output("x holds 4000 ids\n", &e).is_ok());
        assert!(check_output("x holds 300 ids\n", &e).is_err());
        assert!(check_output("x holds  301 ids\n", &e).is_err());
        assert!(check_output("x holds many\n", &e).is_err());
        assert!(check_output("301 ids\n", &e).is_err());
    }

    #[test]
    fn boot_scenario_forbids_a_truncated_memory_map() {
        let boot = named("boot");
        let out = "boot: test kernel\nsilex 1.2.3\nkernel: development (debug system calls present)\nmemory: 200 MiB usable\nmemory: map truncated\n\
                   paging: lower half unmapped\npaging: physmap aliases checked (21 pages)\ninit: all checks passed\n";
        let err = verdict(&boot, out, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains("memory: map truncated"), "{err}");
    }

    /// Sortie complète d'un démarrage normal.
    const BOOT_OUT: &str = "boot: test kernel\nsilex 1.2.3\nkernel: development (debug system calls present)\nmemory: 200 MiB usable\n\
                            paging: lower half unmapped\npaging: physmap aliases checked (21 pages)\n\
                            paging: physmap excludes non-RAM (0xa0000 unmapped)\n\
                            paging: usable regions mapped\nbootimg: 1 file, init 10256 bytes\ntime: utc 1796722784\nframes: 61000 free of 61000\ndma: 16 MiB at 0x1000000\nheap: ok\ntraps: ok\nioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)\ntsc: 3687 MHz, measured\napic: x2apic, timer 100 Hz\ntimer: 10 ticks\nsmp: 1 cpu online\nacpi: 9 tables copied for init (9464 bytes)\ndmesg: readable by init at index 8 (64 KiB)\nframebuffer: 1280x800, stride 1280, bgr at index 4\ndevices: ECAM 0xe0000000-0xf0000000 derivable (1 range), 2 reserved firmware ranges refused\ncaps: ok\ncpu: smep smap umip, xsave 832 bytes\ncpu: kpti off (rdcl_no)\nspec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune\nentry: ok\npcid: off\nuser: init entered at 120 ms\ninit: started\ninit: kept 0 start capabilities, closed 10\npcid: page removed while inactive unreadable after reload\nfault: faulty child killed alone, dead with vector 14 at its address\nsched: alternated 3 times\ntls: ok\nfpu: ok\nclock: utc 1796722784\nwait: deadline never early, waiters woken in order, thread ends notified\nidle: timer interrupts taken while the core rested\nfutex: 2 woken by one wake, refusals and deadline checked\nlazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces\nbig: 600-page seal resumed on WouldBlock, its death served in bounded steps\nresched: a lower band woke init, which ran before the caller resumed\ntree: kill took the subtree, granted handles used, a self-kill never resumed\norphan: a computing grandchild killed its parent, its loaded state forgotten at its end\nreap: a killed child died while another computed alone\ncalls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused\nping: sending 1\npong: received 1, replying 2\nping: received 2\ntransfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved\nsurface: one page shared by handle, read-only for the receiver, written by one and read live by the other\ndeath: server died holding 1 call (peer closed), 2 queued calls kept\ndestroy: 2 queued callers closed, 2 queued receivers refused\nmulti: 3 receivers served 30 calls\nnotify: interrupt woke server\ntimeout: ok\npeer: closed ok\nrevoke: 4 handles closed (1 queued), 1 queued call cancelled\nfast: 398 of 400 switches direct\nfast: 400 of 400 switches direct while a teardown had 23 steps left\nwindow: buffer outside its window refused\nuaf: last endpoint handle moved to a dying receiver, record held by the waiting caller\nlend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back\nsmp: 1 cpus serve threads\nspeedup: 1 threads ran a computation 100 hundredths as fast as one\nsmp: 20 passes of 2 threads x 20000 increments under a futex lock, none lost (0 waits)\nsmp: clock page never backwards over 10000 handoffs between two threads\nsmp: page unmapped while another thread read it: clean fault at its address, no stale read\nsmp: a process killed while its 1 threads computed ended, killed\nfault: exact instruction checked, unknown status pages refused\nfault: probe killed (page fault at 0x0)\nfault: probe killed (stack overflow at 0x503ffffff8)\nfault: probe killed (kernel read at 0xffffffff80000000, protection)\nfault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted\nvm: 100 MiB mapped, first and last page touched\nabi: hostile arguments refused\nacpi-ro: 9 tables copied, MADT local APIC at 0xfee00000, writable map refused\ndmesg-ro: 4000 bytes of kernel log read at index 8, live, writable map refused\nframebuffer-rw: 1280x800, first and last pixels written and read back\ninit: all checks passed\npcid: 1 reloads after an inactive unmap, all flushed\nphysmap: 2 large pages split by seals, 2 kernel frames\n";

    #[test]
    fn boot_scenario_requires_the_usable_regions_to_be_mapped() {
        let boot = named("boot");
        assert!(verdict(&boot, BOOT_OUT, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        let unchecked = BOOT_OUT.replace("paging: usable regions mapped\nbootimg: 1 file, init 10256 bytes\ntime: utc 1796722784\n", "");
        let err = verdict(&boot, &unchecked, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains("paging: usable regions mapped"), "{err}");
    }

    #[test]
    fn boot_scenario_requires_the_boot_image_and_the_utc_time() {
        let boot = named("boot");
        for (line, other) in [
            ("bootimg: 1 file, init 10256 bytes\n", ""),
            ("time: utc 1796722784\n", "time: utc absent\n"),
        ] {
            let out = BOOT_OUT.replace(line, other);
            let err = verdict(&boot, &out, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
            assert!(err.contains(line.split(' ').next().unwrap()), "{err}");
        }
    }

    #[test]
    fn boot_scenario_forbids_reserved_unmapped_regions() {
        let boot = named("boot");
        let out = BOOT_OUT.replace(
            "MiB usable\n",
            "MiB usable\nmemory: unmapped regions reserved\n",
        );
        let err = verdict(&boot, &out, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains("memory: unmapped regions reserved"), "{err}");
    }

    #[test]
    fn unmapped_scenario_expects_the_reserved_regions_then_a_normal_boot() {
        let s = named("unmapped");
        assert_eq!(s.kernel_image, KernelImage::Built);
        assert!(s.kernel_features.is_empty());
        assert_eq!(s.exit_code, Some(EXIT_SUCCESS));
        let out = BOOT_OUT
            .replace(
                "200 MiB usable\n",
                "36 MiB usable\nmemory: unmapped regions reserved\n",
            )
            .replace("dma: 16 MiB at 0x1000000", DMA_NONE)
            .replace("caps: ok", "devices: none, memory map incomplete\ncaps: ok");
        assert!(verdict(&s, &out, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        // Sans le déclassement, le scénario échoue : la ligne est ce qu'il
        // prouve.
        let whole = out.replace("memory: unmapped regions reserved\n", "");
        let err = verdict(&s, &whole, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains("memory: unmapped regions reserved"), "{err}");
        // Toute la mémoire encore comptée : la région n'a pas été déclassée.
        let full = out.replace("36 MiB", "249 MiB");
        assert!(verdict(&s, &full, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        // Le noyau doit ensuite constater ses régions utilisables projetées.
        let unchecked = out.replace("paging: usable regions mapped\nbootimg: 1 file, init 10256 bytes\ntime: utc 1796722784\n", "");
        assert!(verdict(&s, &unchecked, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        let truncated = out.replace("MiB usable\n", "MiB usable\nmemory: map truncated\n");
        assert!(verdict(&s, &truncated, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    #[test]
    fn boot_scenario_requires_the_lower_half_to_be_unmapped() {
        let boot = named("boot");
        let out = "boot: test kernel\nsilex 1.2.3\nkernel: development (debug system calls present)\nmemory: 200 MiB usable\ninit: all checks passed\n";
        let err = verdict(&boot, out, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains("paging: lower half unmapped"), "{err}");
    }

    #[test]
    fn only_the_selftest_scenarios_use_a_loader_feature() {
        for s in scenarios("1.2.3") {
            let expected: &[&str] = match s.name {
                "truncate" => &["selftest-truncate"],
                "unmapped" => &["selftest-unmapped"],
                "acpi-reserved" => &["selftest-acpi-reserved"],
                "bootimg-over-bootinfo" => &["selftest-bootimg-over-bootinfo"],
                "bootimg-over-tables" => &["selftest-bootimg-over-tables"],
                "screen-high" => &["selftest-high-framebuffer"],
                "screen-reserved" | "display-over-screen" | "display-table" => {
                    &["selftest-reserved-framebuffer"]
                }
                _ => &[],
            };
            assert_eq!(s.boot_features, expected, "{}", s.name);
        }
    }

    #[test]
    fn truncate_scenario_expects_the_truncation_then_a_normal_boot() {
        let s = named("truncate");
        assert_eq!(s.kernel_image, KernelImage::Built);
        assert!(s.kernel_features.is_empty());
        assert_eq!(s.exit_code, Some(EXIT_SUCCESS));
        let out = "boot: test kernel\nsilex 1.2.3\nkernel: development (debug system calls present)\nmemory: 3 MiB usable\nmemory: map truncated\n\
                   paging: lower half unmapped\npaging: physmap aliases checked (21 pages)\n\
                   paging: physmap non-RAM check skipped (map truncated)\n\
                   paging: usable regions mapped\nbootimg: 1 file, init 10256 bytes\ntime: utc 1796722784\nframes: 700 free of 700\ndma: none, no 16 MiB contiguous region\nheap: ok\ntraps: ok\nioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)\ntsc: 3687 MHz, measured\napic: x2apic, timer 100 Hz\ntimer: 10 ticks\nsmp: 1 cpu online\ndevices: none, memory map incomplete\ncaps: ok\ncpu: smep smap umip, xsave 832 bytes\ncpu: kpti off (rdcl_no)\nspec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune\nentry: ok\npcid: off\nuser: init entered at 120 ms\ninit: started\ninit: kept 0 start capabilities, closed 10\npcid: page removed while inactive unreadable after reload\nfault: faulty child killed alone, dead with vector 14 at its address\nsched: alternated 3 times\ntls: ok\nfpu: ok\nclock: utc 1796722784\nwait: deadline never early, waiters woken in order, thread ends notified\nidle: timer interrupts taken while the core rested\nfutex: 2 woken by one wake, refusals and deadline checked\nlazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces\nbig: 600-page seal resumed on WouldBlock, its death served in bounded steps\nresched: a lower band woke init, which ran before the caller resumed\ntree: kill took the subtree, granted handles used, a self-kill never resumed\norphan: a computing grandchild killed its parent, its loaded state forgotten at its end\nreap: a killed child died while another computed alone\ncalls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused\nping: sending 1\npong: received 1, replying 2\nping: received 2\ntransfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved\nsurface: one page shared by handle, read-only for the receiver, written by one and read live by the other\ndeath: server died holding 1 call (peer closed), 2 queued calls kept\ndestroy: 2 queued callers closed, 2 queued receivers refused\nmulti: 3 receivers served 30 calls\nnotify: interrupt woke server\ntimeout: ok\npeer: closed ok\nrevoke: 4 handles closed (1 queued), 1 queued call cancelled\nfast: 398 of 400 switches direct\nfast: 400 of 400 switches direct while a teardown had 23 steps left\nwindow: buffer outside its window refused\nuaf: last endpoint handle moved to a dying receiver, record held by the waiting caller\nlend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back\nsmp: 1 cpus serve threads\nspeedup: 1 threads ran a computation 100 hundredths as fast as one\nsmp: 20 passes of 2 threads x 20000 increments under a futex lock, none lost (0 waits)\nsmp: clock page never backwards over 10000 handoffs between two threads\nsmp: page unmapped while another thread read it: clean fault at its address, no stale read\nsmp: a process killed while its 1 threads computed ended, killed\nfault: exact instruction checked, unknown status pages refused\nfault: probe killed (page fault at 0x0)\nfault: probe killed (stack overflow at 0x503ffffff8)\nfault: probe killed (kernel read at 0xffffffff80000000, protection)\nfault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted\nvm: 100 MiB mapped, first and last page touched\nabi: hostile arguments refused\nacpi-ro: 9 tables copied, MADT local APIC at 0xfee00000, writable map refused\ndmesg-ro: 4000 bytes of kernel log read at index 8, live, writable map refused\nframebuffer-rw: 1280x800, first and last pixels written and read back\ninit: all checks passed\npcid: 1 reloads after an inactive unmap, all flushed\nphysmap: 2 large pages split by seals, 2 kernel frames\n";
        assert!(verdict(&s, out, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        // Carte tronquée : le contrôle de 0xa0000 doit être sauté, jamais
        // conclu sur une carte incomplète.
        let checked = out.replace(
            "paging: physmap non-RAM check skipped (map truncated)",
            NON_RAM_UNMAPPED,
        );
        let err = verdict(&s, &checked, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains(NON_RAM_UNMAPPED), "{err}");
        let listed = out.replace("(map truncated)", "(0xa0000 listed as RAM)");
        assert!(verdict(&s, &listed, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        // Sans troncature, le scénario échoue : la ligne est ce qu'il prouve.
        let whole = out.replace("memory: map truncated\n", "");
        assert!(verdict(&s, &whole, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        // La troncature ne doit pas empêcher le démarrage.
        let stopped = "boot: test kernel\nsilex 1.2.3\nkernel: development (debug system calls present)\nmemory: 3 MiB usable\nmemory: map truncated\n";
        assert!(verdict(&s, stopped, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
        // Bornes propres : la mémoire décrite est réduite aux premières régions.
        let normal = out.replace("3 MiB", "249 MiB");
        assert!(verdict(&s, &normal, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    #[test]
    fn lowhalf_scenario_expects_a_described_page_fault_at_the_probe() {
        let s = named("lowhalf");
        assert_eq!(s.kernel_features, ["selftest-lowhalf"]);
        let out = "silex 1.2.3\npaging: lower half unmapped\nlowhalf: probing\n\
                   panic: page fault at rip 0xffffffff80001234, error 0x0 \
                   (not present, read, supervisor), cr2 0x1000\n";
        assert!(verdict(&s, out, &RunEnd::Exited(EXIT_FAILURE), &[]).is_ok());
        // La lecture a abouti : la moitié basse est encore projetée.
        let mapped = "silex 1.2.3\npaging: lower half unmapped\nlowhalf: probing\n\
                      lowhalf: STILL MAPPED\n";
        let err = verdict(&s, mapped, &RunEnd::Exited(EXIT_FAILURE), &[]).unwrap_err();
        assert!(err.contains("STILL MAPPED"), "{err}");
        // Triple faute (exceptions non décrites), autre adresse, autre
        // code de sortie, délai dépassé : refusés.
        assert!(verdict(&s, out, &RunEnd::Exited(EXIT_TRIPLE_FAULT), &[]).is_err());
        let elsewhere = out.replace("cr2 0x1000", "cr2 0x2000");
        assert!(verdict(&s, &elsewhere, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
        // L'adresse est exacte : 0x10000 commence par 0x1000 sans l'être.
        let longer = out.replace("cr2 0x1000", "cr2 0x10000");
        assert!(verdict(&s, &longer, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
        assert!(verdict(&s, out, &RunEnd::TimedOut, &[]).is_err());
        assert!(verdict(&s, out, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        let unprobed = "silex 1.2.3\npaging: lower half unmapped\n";
        assert!(verdict(&s, unprobed, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
    }

    #[test]
    fn the_boot_scenario_expects_the_trap_self_test() {
        let s = named("boot");
        assert!(
            s.expects.contains(&contains("traps: ok")),
            "{:?}",
            s.expects
        );
    }

    #[test]
    fn the_boot_scenario_expects_the_apic_in_x2apic_mode_after_the_traps() {
        for name in ["boot", "big-memory"] {
            let s = named(name);
            let at = |e: &Expect| s.expects.iter().position(|x| x == e);
            let traps = at(&contains("traps: ok")).unwrap();
            let apic = at(&contains("apic: x2apic, timer 100 Hz")).expect(name);
            let timer = at(&contains("timer: 10 ticks")).expect(name);
            let boot = at(&contains("init: all checks passed")).expect(name);
            assert!(traps < apic && apic < timer && timer < boot, "{name}");
            assert!(s.cpu_flags.is_empty(), "{name}");
        }
    }

    #[test]
    fn the_no_x2apic_scenario_hides_x2apic_and_expects_the_xapic_mode() {
        let s = named("no-x2apic");
        assert_eq!(s.cpu_flags, ["x2apic=off"]);
        assert!(s.kernel_features.is_empty());
        let ok = "silex 1.2.3\nheap: ok\ntraps: ok\nioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)\ntsc: 3687 MHz, measured\napic: xapic, timer 100 Hz\n\
                  timer: 10 ticks\nsmp: 1 cpu online\nacpi: 9 tables copied for init (9464 bytes)\ndmesg: readable by init at index 8 (64 KiB)\nframebuffer: 1280x800, stride 1280, bgr at index 4\ndevices: ECAM 0xe0000000-0xf0000000 derivable (1 range), 2 reserved firmware ranges refused\ncaps: ok\ncpu: smep smap umip, xsave 832 bytes\ncpu: kpti off (rdcl_no)\nspec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune\nentry: ok\npcid: off\nuser: init entered at 120 ms\ninit: started\npcid: page removed while inactive unreadable after reload\nfault: faulty child killed alone, dead with vector 14 at its address\nsched: alternated 3 times\ntls: ok\nfpu: ok\nclock: utc 1796722784\nwait: deadline never early, waiters woken in order, thread ends notified\nidle: timer interrupts taken while the core rested\nfutex: 2 woken by one wake, refusals and deadline checked\nlazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces\nbig: 600-page seal resumed on WouldBlock, its death served in bounded steps\nresched: a lower band woke init, which ran before the caller resumed\ntree: kill took the subtree, granted handles used, a self-kill never resumed\norphan: a computing grandchild killed its parent, its loaded state forgotten at its end\nreap: a killed child died while another computed alone\ncalls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused\nping: sending 1\npong: received 1, replying 2\nping: received 2\ntransfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved\nsurface: one page shared by handle, read-only for the receiver, written by one and read live by the other\ndeath: server died holding 1 call (peer closed), 2 queued calls kept\ndestroy: 2 queued callers closed, 2 queued receivers refused\nmulti: 3 receivers served 30 calls\nnotify: interrupt woke server\ntimeout: ok\npeer: closed ok\nrevoke: 4 handles closed (1 queued), 1 queued call cancelled\nfast: 398 of 400 switches direct\nfast: 400 of 400 switches direct while a teardown had 23 steps left\nwindow: buffer outside its window refused\nuaf: last endpoint handle moved to a dying receiver, record held by the waiting caller\nlend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back\nsmp: 1 cpus serve threads\nspeedup: 1 threads ran a computation 100 hundredths as fast as one\nsmp: 20 passes of 2 threads x 20000 increments under a futex lock, none lost (0 waits)\nsmp: clock page never backwards over 10000 handoffs between two threads\nsmp: page unmapped while another thread read it: clean fault at its address, no stale read\nsmp: a process killed while its 1 threads computed ended, killed\nfault: exact instruction checked, unknown status pages refused\nfault: probe killed (page fault at 0x0)\nfault: probe killed (stack overflow at 0x503ffffff8)\nfault: probe killed (kernel read at 0xffffffff80000000, protection)\nfault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted\nvm: 100 MiB mapped, first and last page touched\nabi: hostile arguments refused\nacpi-ro: 9 tables copied, MADT local APIC at 0xfee00000, writable map refused\ndmesg-ro: 4000 bytes of kernel log read at index 8, live, writable map refused\nframebuffer-rw: 1280x800, first and last pixels written and read back\ninit: all checks passed\npcid: 1 reloads after an inactive unmap, all flushed\nphysmap: 2 large pages split by seals, 2 kernel frames\n";
        assert!(verdict(&s, ok, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        let x2 = "silex 1.2.3\nheap: ok\ntraps: ok\nioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)\ntsc: 3687 MHz, measured\napic: x2apic, timer 100 Hz\n\
                  timer: 10 ticks\nsmp: 1 cpu online\nacpi: 9 tables copied for init (9464 bytes)\ndmesg: readable by init at index 8 (64 KiB)\nframebuffer: 1280x800, stride 1280, bgr at index 4\ndevices: ECAM 0xe0000000-0xf0000000 derivable (1 range), 2 reserved firmware ranges refused\ncaps: ok\ncpu: smep smap umip, xsave 832 bytes\ncpu: kpti off (rdcl_no)\nspec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune\nentry: ok\npcid: off\nuser: init entered at 120 ms\ninit: started\npcid: page removed while inactive unreadable after reload\nfault: faulty child killed alone, dead with vector 14 at its address\nsched: alternated 3 times\ntls: ok\nfpu: ok\nclock: utc 1796722784\nwait: deadline never early, waiters woken in order, thread ends notified\nidle: timer interrupts taken while the core rested\nfutex: 2 woken by one wake, refusals and deadline checked\nlazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces\nbig: 600-page seal resumed on WouldBlock, its death served in bounded steps\nresched: a lower band woke init, which ran before the caller resumed\ntree: kill took the subtree, granted handles used, a self-kill never resumed\norphan: a computing grandchild killed its parent, its loaded state forgotten at its end\nreap: a killed child died while another computed alone\ncalls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused\nping: sending 1\npong: received 1, replying 2\nping: received 2\ntransfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved\nsurface: one page shared by handle, read-only for the receiver, written by one and read live by the other\ndeath: server died holding 1 call (peer closed), 2 queued calls kept\ndestroy: 2 queued callers closed, 2 queued receivers refused\nmulti: 3 receivers served 30 calls\nnotify: interrupt woke server\ntimeout: ok\npeer: closed ok\nrevoke: 4 handles closed (1 queued), 1 queued call cancelled\nfast: 398 of 400 switches direct\nfast: 400 of 400 switches direct while a teardown had 23 steps left\nwindow: buffer outside its window refused\nuaf: last endpoint handle moved to a dying receiver, record held by the waiting caller\nlend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back\nsmp: 1 cpus serve threads\nspeedup: 1 threads ran a computation 100 hundredths as fast as one\nsmp: 20 passes of 2 threads x 20000 increments under a futex lock, none lost (0 waits)\nsmp: clock page never backwards over 10000 handoffs between two threads\nsmp: page unmapped while another thread read it: clean fault at its address, no stale read\nsmp: a process killed while its 1 threads computed ended, killed\nfault: exact instruction checked, unknown status pages refused\nfault: probe killed (page fault at 0x0)\nfault: probe killed (stack overflow at 0x503ffffff8)\nfault: probe killed (kernel read at 0xffffffff80000000, protection)\nfault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted\nvm: 100 MiB mapped, first and last page touched\nabi: hostile arguments refused\nacpi-ro: 9 tables copied, MADT local APIC at 0xfee00000, writable map refused\ndmesg-ro: 4000 bytes of kernel log read at index 8, live, writable map refused\nframebuffer-rw: 1280x800, first and last pixels written and read back\ninit: all checks passed\npcid: 1 reloads after an inactive unmap, all flushed\nphysmap: 2 large pages split by seals, 2 kernel frames\n";
        assert!(verdict(&s, x2, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        let silent = "silex 1.2.3\nheap: ok\ntraps: ok\nioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)\ntsc: 3687 MHz, measured\napic: xapic, timer 100 Hz\ninit: all checks passed\n";
        assert!(verdict(&s, silent, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        let early = "silex 1.2.3\nheap: ok\napic: xapic, timer 100 Hz\ntraps: ok\n\
                     timer: 10 ticks\nsmp: 1 cpu online\nacpi: 9 tables copied for init (9464 bytes)\ndmesg: readable by init at index 8 (64 KiB)\nframebuffer: 1280x800, stride 1280, bgr at index 4\ndevices: ECAM 0xe0000000-0xf0000000 derivable (1 range), 2 reserved firmware ranges refused\ncaps: ok\ncpu: smep smap umip, xsave 832 bytes\ncpu: kpti off (rdcl_no)\nspec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune\nentry: ok\npcid: off\nuser: init entered at 120 ms\ninit: started\npcid: page removed while inactive unreadable after reload\nfault: faulty child killed alone, dead with vector 14 at its address\nsched: alternated 3 times\ntls: ok\nfpu: ok\nclock: utc 1796722784\nwait: deadline never early, waiters woken in order, thread ends notified\nidle: timer interrupts taken while the core rested\nfutex: 2 woken by one wake, refusals and deadline checked\nlazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces\nbig: 600-page seal resumed on WouldBlock, its death served in bounded steps\nresched: a lower band woke init, which ran before the caller resumed\ntree: kill took the subtree, granted handles used, a self-kill never resumed\norphan: a computing grandchild killed its parent, its loaded state forgotten at its end\nreap: a killed child died while another computed alone\ncalls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused\nping: sending 1\npong: received 1, replying 2\nping: received 2\ntransfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved\nsurface: one page shared by handle, read-only for the receiver, written by one and read live by the other\ndeath: server died holding 1 call (peer closed), 2 queued calls kept\ndestroy: 2 queued callers closed, 2 queued receivers refused\nmulti: 3 receivers served 30 calls\nnotify: interrupt woke server\ntimeout: ok\npeer: closed ok\nrevoke: 4 handles closed (1 queued), 1 queued call cancelled\nfast: 398 of 400 switches direct\nfast: 400 of 400 switches direct while a teardown had 23 steps left\nwindow: buffer outside its window refused\nuaf: last endpoint handle moved to a dying receiver, record held by the waiting caller\nlend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back\nsmp: 1 cpus serve threads\nspeedup: 1 threads ran a computation 100 hundredths as fast as one\nsmp: 20 passes of 2 threads x 20000 increments under a futex lock, none lost (0 waits)\nsmp: clock page never backwards over 10000 handoffs between two threads\nsmp: page unmapped while another thread read it: clean fault at its address, no stale read\nsmp: a process killed while its 1 threads computed ended, killed\nfault: exact instruction checked, unknown status pages refused\nfault: probe killed (page fault at 0x0)\nfault: probe killed (stack overflow at 0x503ffffff8)\nfault: probe killed (kernel read at 0xffffffff80000000, protection)\nfault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted\nvm: 100 MiB mapped, first and last page touched\nabi: hostile arguments refused\nacpi-ro: 9 tables copied, MADT local APIC at 0xfee00000, writable map refused\ndmesg-ro: 4000 bytes of kernel log read at index 8, live, writable map refused\nframebuffer-rw: 1280x800, first and last pixels written and read back\ninit: all checks passed\npcid: 1 reloads after an inactive unmap, all flushed\nphysmap: 2 large pages split by seals, 2 kernel frames\n";
        assert!(verdict(&s, early, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        assert!(verdict(&s, ok, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
        for other in scenarios("1.2.3") {
            if ![
                "no-x2apic",
                "no-smap",
                "no-xsave",
                "kpti-nopcid",
                "nmi-user-ibrs",
                "spec-ibrs",
                "spec-ibrs-hw",
                "deadline-no-arat",
                "deadline-no-invariant-tsc",
            ]
            .contains(&other.name)
            {
                assert!(other.cpu_flags.is_empty(), "{}", other.name);
            }
        }
    }

    #[test]
    fn supervisor_access_scenarios_require_the_described_fault_and_refuse_an_escape() {
        let cases = [
            (
                "smep",
                "selftest-smep",
                "smep: calling 0x40003c\n\
                 panic: page fault at rip 0x40003c, error 0x11 \
                 (protection violation, instruction fetch, supervisor), cr2 0x40003c\n",
                "smep: NOT ENFORCED\n",
            ),
            (
                "smap",
                "selftest-smap",
                "smap: reading 0x400000\n\
                 panic: page fault at rip 0xffffffff80004321, error 0x1 \
                 (protection violation, read, supervisor), cr2 0x400000\n",
                "smap: NOT ENFORCED\n",
            ),
            (
                "exec-alias",
                "selftest-exec-alias",
                "exec-alias: writing 0xffff80000e035000\n\
                 panic: page fault at rip 0xffffffff80004321, error 0x3 \
                 (protection violation, write, supervisor), cr2 0xffff80000e035000\n",
                "exec-alias: STILL WRITABLE\n",
            ),
            (
                "seal-alias",
                "selftest-seal-alias",
                "seal-alias: writing 0xffff800001234000\n\
                 panic: page fault at rip 0xffffffff80004321, error 0x3 \
                 (protection violation, write, supervisor), cr2 0xffff800001234000\n",
                "seal-alias: STILL WRITABLE\n",
            ),
        ];
        let head = "silex 1.2.3\nheap: ok\ntraps: ok\n";
        for (name, feature, fault, escaped) in cases {
            let s = named(name);
            assert_eq!(s.kernel_features, [feature], "{name}");
            let out = format!("{head}{fault}");
            assert_eq!(
                verdict(&s, &out, &RunEnd::Exited(EXIT_FAILURE), &[]),
                Ok(()),
                "{name}"
            );
            // L'accès a réussi : la ligne d'échappée est interdite, même
            // suivie d'une faute.
            let escape = format!("{head}{escaped}{fault}");
            assert!(
                verdict(&s, &escape, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err(),
                "{name}"
            );
            // Une autre faute (page absente) ne prouve rien.
            let absent = out.replace("protection violation", "not present");
            assert!(
                verdict(&s, &absent, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err(),
                "{name}"
            );
        }
    }

    #[test]
    fn fault_scenarios_expect_a_described_exception_after_the_trap_self_test() {
        let cases = [
            (
                "page-fault",
                "selftest-page-fault",
                "page-fault: reading 0xffffffffd1000000\n\
                 panic: page fault at rip 0xffffffff80004321, error 0x0 \
                 (not present, read, supervisor), cr2 0xffffffffd1000000\n",
            ),
            (
                "divide-error",
                "selftest-divide-error",
                "divide-error: dividing by zero\n\
                 panic: divide error at rip 0xffffffff80004321\n",
            ),
            (
                "stack-overflow",
                "selftest-stack-overflow",
                "stack-overflow: recursing\n\
                 panic: kernel stack overflow (cr2 0xffffffffc8000ff8, cpu 0 stack): double fault \
                 at rip 0xffffffff80004321, error 0x0\n",
            ),
            (
                "early-vector-32",
                "selftest-early-vector-32",
                "early-vector-32: raising\n\
                 panic: unexpected interrupt (vector 32) at rip 0xffffffff80004321\n",
            ),
        ];
        for (name, feature, fault) in cases {
            let s = named(name);
            assert_eq!(s.kernel_features, [feature], "{name}");
            let head = "silex 1.2.3\nheap: ok\ntraps: ok\n";
            let out = format!("{head}{fault}");
            assert!(
                verdict(&s, &out, &RunEnd::Exited(EXIT_FAILURE), &[]).is_ok(),
                "{name}"
            );
            // Une triple faute, un délai dépassé, un démarrage qui
            // continue : refusés.
            assert!(verdict(&s, &out, &RunEnd::Exited(EXIT_TRIPLE_FAULT), &[]).is_err());
            assert!(verdict(&s, &out, &RunEnd::TimedOut, &[]).is_err());
            let survived = format!("{out}{name}: NOT FAULTED\ninit: all checks passed\n");
            assert!(
                verdict(&s, &survived, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err(),
                "{name}"
            );
            // Sans l'autotest des trappes avant la faute : refusé.
            let untested = format!("silex 1.2.3\nheap: ok\n{fault}");
            assert!(
                verdict(&s, &untested, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err(),
                "{name}"
            );
        }
        // Le vecteur 32 avant la prise en main de l'APIC n'est pas un
        // battement.
        let s = named("early-vector-32");
        let ticked = "silex 1.2.3\nheap: ok\ntraps: ok\nearly-vector-32: raising\n\
                      early-vector-32: NOT FAULTED\n";
        assert!(verdict(&s, ticked, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
        // L'adresse de la faute de page est exacte, chiffre par chiffre.
        let s = named("page-fault");
        let longer = "silex 1.2.3\nheap: ok\ntraps: ok\npage-fault: reading 0xffffffffd1000000\n\
                      panic: page fault at rip 0x1, error 0x0 (not present, read, supervisor), \
                      cr2 0xffffffffd10000000\n";
        assert!(verdict(&s, longer, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
        // Une faute de page ailleurs que dans la garde de la pile n'est pas
        // un débordement.
        let s = named("stack-overflow");
        let pf = "silex 1.2.3\nheap: ok\ntraps: ok\nstack-overflow: recursing\n\
                  panic: page fault at rip 0x1, error 0x0 (not present, read, supervisor), \
                  cr2 0x1000\n";
        assert!(verdict(&s, pf, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
    }

    #[test]
    fn a_panic_announced_by_an_all_of_expectation_is_not_unexpected() {
        let e = [Expect::AllOf(vec!["panic: x".to_string(), "y".to_string()])];
        assert!(!has_unexpected_panic("panic: x y\n", &e));
        let other = [Expect::AllOf(vec!["a".to_string()])];
        assert!(has_unexpected_panic("panic: x\n", &other));
    }

    /// Lignes de `output` passées une à une au moniteur de `s` ; renvoie
    /// la décision prise après chacune.
    fn watched(s: &Scenario, output: &str) -> Vec<Watch> {
        let mut monitor = Monitor::new(s);
        output
            .split_inclusive('\n')
            .map(|l| monitor.line(l))
            .collect()
    }

    #[test]
    fn a_forbidden_line_stops_every_kind_of_scenario_at_once() {
        // Sans code attendu : refus puis démarrage quand même.
        let wx = refusal();
        assert_eq!(
            watched(&wx, "BdsDxe: starting\ninit: all checks passed\n"),
            [Watch::Continue, Watch::Stop]
        );
        // Avec code attendu : menu affiché alors qu'il est interdit.
        let boot = named("boot");
        assert_eq!(
            watched(&boot, "silex 1.2.3\nSilex boot menu\n"),
            [Watch::Continue, Watch::Stop]
        );
        // Arrêt de QEMU par lui-même attendu (panique décrite).
        let lowhalf = named("lowhalf");
        assert_eq!(
            watched(&lowhalf, "lowhalf: probing\nlowhalf: STILL MAPPED\n"),
            [Watch::Continue, Watch::Stop]
        );
    }

    #[test]
    fn met_expectations_start_a_grace_period_only_without_an_exit_code() {
        let wx = refusal();
        let out = format!("{REFUSED}\n{RETURNED} Boot0002: Load Error\nmore\n");
        assert_eq!(
            watched(&wx, &out),
            [Watch::Continue, Watch::StopAfter(GRACE), Watch::Continue]
        );
        // Code de sortie attendu : on attend la fin de QEMU.
        let boot = named("boot");
        let out = "boot: test kernel\nsilex 1.2.3\nkernel: development (debug system calls present)\nmemory: 200 MiB usable\npaging: lower half unmapped\n\
                   paging: physmap aliases checked (21 pages)\n\
                   paging: physmap excludes non-RAM (0xa0000 unmapped)\ninit: all checks passed\n";
        assert!(watched(&boot, out).iter().all(|w| *w == Watch::Continue));
    }

    #[test]
    fn the_monitor_follows_the_expectations_like_check_output() {
        let wx = refusal();
        // Dans le désordre : jamais satisfaites.
        let out = format!("{RETURNED} Boot0002: Load Error\n{REFUSED}\n");
        assert!(check_output(&out, &wx.expects).is_err());
        assert!(watched(&wx, &out).iter().all(|w| *w == Watch::Continue));
    }

    const REFUSED: &str = "boot: error: bad ELF magic";
    const RETURNED: &str = "BdsDxe: failed to start";

    /// Scénario d'un refus sans code de sortie (le micrologiciel reprend la
    /// main), comme ceux du chargeur, que Galet éprouve : deux attentes
    /// dans l'ordre, démarrage du noyau interdit.
    fn refusal() -> Scenario {
        Scenario {
            name: "refusal",
            expects: vec![contains(REFUSED), contains(RETURNED)],
            exit_code: None,
            forbids: vec!["init: all checks passed"],
            ..named("boot")
        }
    }

    #[test]
    fn the_grace_period_is_two_seconds() {
        assert_eq!(GRACE, Duration::from_secs(2));
    }

    #[test]
    fn a_stopped_run_names_the_forbidden_text() {
        let s = refusal();
        let out = "boot: error: bad ELF magic\ninit: all checks passed\n";
        let err = verdict(&s, out, &RunEnd::Stopped, &[]).unwrap_err();
        assert!(
            err.contains("texte interdit") && err.contains("init: all checks passed"),
            "{err}"
        );
        // Même après un délai dépassé, le texte interdit est le diagnostic.
        let err = verdict(&s, out, &RunEnd::TimedOut, &[]).unwrap_err();
        assert!(err.contains("init: all checks passed"), "{err}");
        // Un arrêt immédiat sans texte interdit n'est jamais un succès.
        let ok = format!("{REFUSED}\n{RETURNED} x\n");
        assert!(verdict(&s, &ok, &RunEnd::Stopped, &[]).is_err());
    }

    #[test]
    fn boot_scenario_requires_the_physmap_aliases_to_be_checked() {
        let boot = named("boot");
        let out = "boot: test kernel\nsilex 1.2.3\nkernel: development (debug system calls present)\nmemory: 200 MiB usable\npaging: lower half unmapped\ninit: all checks passed\n";
        let err = verdict(&boot, out, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains("paging: physmap aliases checked"), "{err}");
    }

    #[test]
    fn every_booting_scenario_requires_a_plausible_count_of_checked_alias_pages() {
        // Au moins une page par segment du noyau (texte, constantes,
        // données) et toutes celles de la pile.
        assert_eq!(MIN_ALIAS_PAGES, 3 + basalte_boot_info::KERNEL_STACK_PAGES);
        for name in ["boot", "truncate", "unmapped"] {
            let s = named(name);
            let out = match name {
                "truncate" => TRUNCATE_OUT,
                "unmapped" => UNMAPPED_OUT,
                _ => BOOT_OUT,
            };
            assert!(
                verdict(&s, out, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok(),
                "{name}"
            );
            // Ligne sans compte (format d'avant) ou compte trop petit : refusé.
            for line in [
                "paging: physmap aliases checked\n".to_string(),
                format!(
                    "paging: physmap aliases checked ({} pages)\n",
                    MIN_ALIAS_PAGES - 1
                ),
            ] {
                let bad = out.replace("paging: physmap aliases checked (21 pages)\n", &line);
                let err = verdict(&s, &bad, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
                assert!(
                    err.contains("paging: physmap aliases checked ("),
                    "{name}: {err}"
                );
            }
        }
    }

    /// Sortie complète du scénario `truncate`.
    const TRUNCATE_OUT: &str = "boot: test kernel\nsilex 1.2.3\nkernel: development (debug system calls present)\nmemory: 3 MiB usable\nmemory: map truncated\n\
                                paging: lower half unmapped\npaging: physmap aliases checked (21 pages)\n\
                                paging: physmap non-RAM check skipped (map truncated)\n\
                                paging: usable regions mapped\nbootimg: 1 file, init 10256 bytes\ntime: utc 1796722784\nframes: 700 free of 700\ndma: none, no 16 MiB contiguous region\nheap: ok\ntraps: ok\nioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)\ntsc: 3687 MHz, measured\napic: x2apic, timer 100 Hz\ntimer: 10 ticks\nsmp: 1 cpu online\ndevices: none, memory map incomplete\ncaps: ok\ncpu: smep smap umip, xsave 832 bytes\ncpu: kpti off (rdcl_no)\nspec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune\nentry: ok\npcid: off\nuser: init entered at 120 ms\ninit: started\npcid: page removed while inactive unreadable after reload\nfault: faulty child killed alone, dead with vector 14 at its address\nsched: alternated 3 times\ntls: ok\nfpu: ok\nclock: utc 1796722784\nwait: deadline never early, waiters woken in order, thread ends notified\nidle: timer interrupts taken while the core rested\nfutex: 2 woken by one wake, refusals and deadline checked\nlazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces\nbig: 600-page seal resumed on WouldBlock, its death served in bounded steps\nresched: a lower band woke init, which ran before the caller resumed\ntree: kill took the subtree, granted handles used, a self-kill never resumed\norphan: a computing grandchild killed its parent, its loaded state forgotten at its end\nreap: a killed child died while another computed alone\ncalls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused\nping: sending 1\npong: received 1, replying 2\nping: received 2\ntransfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved\nsurface: one page shared by handle, read-only for the receiver, written by one and read live by the other\ndeath: server died holding 1 call (peer closed), 2 queued calls kept\ndestroy: 2 queued callers closed, 2 queued receivers refused\nmulti: 3 receivers served 30 calls\nnotify: interrupt woke server\ntimeout: ok\npeer: closed ok\nrevoke: 4 handles closed (1 queued), 1 queued call cancelled\nfast: 398 of 400 switches direct\nfast: 400 of 400 switches direct while a teardown had 23 steps left\nwindow: buffer outside its window refused\nuaf: last endpoint handle moved to a dying receiver, record held by the waiting caller\nlend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back\nsmp: 1 cpus serve threads\nspeedup: 1 threads ran a computation 100 hundredths as fast as one\nsmp: 20 passes of 2 threads x 20000 increments under a futex lock, none lost (0 waits)\nsmp: clock page never backwards over 10000 handoffs between two threads\nsmp: page unmapped while another thread read it: clean fault at its address, no stale read\nsmp: a process killed while its 1 threads computed ended, killed\nfault: exact instruction checked, unknown status pages refused\nfault: probe killed (page fault at 0x0)\nfault: probe killed (stack overflow at 0x503ffffff8)\nfault: probe killed (kernel read at 0xffffffff80000000, protection)\nfault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted\nvm: 100 MiB mapped, first and last page touched\nabi: hostile arguments refused\nacpi-ro: 9 tables copied, MADT local APIC at 0xfee00000, writable map refused\ndmesg-ro: 4000 bytes of kernel log read at index 8, live, writable map refused\nframebuffer-rw: 1280x800, first and last pixels written and read back\ninit: all checks passed\npcid: 1 reloads after an inactive unmap, all flushed\nphysmap: 2 large pages split by seals, 2 kernel frames\n";

    /// Sortie complète du scénario `unmapped`.
    const UNMAPPED_OUT: &str = "boot: test kernel\nsilex 1.2.3\nkernel: development (debug system calls present)\nmemory: 100 MiB usable\nmemory: unmapped regions reserved\n\
                                paging: lower half unmapped\npaging: physmap aliases checked (21 pages)\n\
                                paging: physmap excludes non-RAM (0xa0000 unmapped)\n\
                                paging: usable regions mapped\nbootimg: 1 file, init 10256 bytes\ntime: utc 1796722784\nframes: 25000 free of 25000\ndma: none, no 16 MiB contiguous region\nheap: ok\ntraps: ok\nioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)\ntsc: 3687 MHz, measured\napic: x2apic, timer 100 Hz\ntimer: 10 ticks\nsmp: 1 cpu online\ndevices: none, memory map incomplete\ncaps: ok\ncpu: smep smap umip, xsave 832 bytes\ncpu: kpti off (rdcl_no)\nspec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune\nentry: ok\npcid: off\nuser: init entered at 120 ms\ninit: started\npcid: page removed while inactive unreadable after reload\nfault: faulty child killed alone, dead with vector 14 at its address\nsched: alternated 3 times\ntls: ok\nfpu: ok\nclock: utc 1796722784\nwait: deadline never early, waiters woken in order, thread ends notified\nidle: timer interrupts taken while the core rested\nfutex: 2 woken by one wake, refusals and deadline checked\nlazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces\nbig: 600-page seal resumed on WouldBlock, its death served in bounded steps\nresched: a lower band woke init, which ran before the caller resumed\ntree: kill took the subtree, granted handles used, a self-kill never resumed\norphan: a computing grandchild killed its parent, its loaded state forgotten at its end\nreap: a killed child died while another computed alone\ncalls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused\nping: sending 1\npong: received 1, replying 2\nping: received 2\ntransfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved\nsurface: one page shared by handle, read-only for the receiver, written by one and read live by the other\ndeath: server died holding 1 call (peer closed), 2 queued calls kept\ndestroy: 2 queued callers closed, 2 queued receivers refused\nmulti: 3 receivers served 30 calls\nnotify: interrupt woke server\ntimeout: ok\npeer: closed ok\nrevoke: 4 handles closed (1 queued), 1 queued call cancelled\nfast: 398 of 400 switches direct\nfast: 400 of 400 switches direct while a teardown had 23 steps left\nwindow: buffer outside its window refused\nuaf: last endpoint handle moved to a dying receiver, record held by the waiting caller\nlend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back\nsmp: 1 cpus serve threads\nspeedup: 1 threads ran a computation 100 hundredths as fast as one\nsmp: 20 passes of 2 threads x 20000 increments under a futex lock, none lost (0 waits)\nsmp: clock page never backwards over 10000 handoffs between two threads\nsmp: page unmapped while another thread read it: clean fault at its address, no stale read\nsmp: a process killed while its 1 threads computed ended, killed\nfault: exact instruction checked, unknown status pages refused\nfault: probe killed (page fault at 0x0)\nfault: probe killed (stack overflow at 0x503ffffff8)\nfault: probe killed (kernel read at 0xffffffff80000000, protection)\nfault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted\nvm: 100 MiB mapped, first and last page touched\nabi: hostile arguments refused\nacpi-ro: 9 tables copied, MADT local APIC at 0xfee00000, writable map refused\ndmesg-ro: 4000 bytes of kernel log read at index 8, live, writable map refused\nframebuffer-rw: 1280x800, first and last pixels written and read back\ninit: all checks passed\npcid: 1 reloads after an inactive unmap, all flushed\nphysmap: 2 large pages split by seals, 2 kernel frames\n";

    #[test]
    fn boot_scenario_requires_non_ram_to_be_left_out_of_the_physmap() {
        let boot = named("boot");
        let out = "boot: test kernel\nsilex 1.2.3\nkernel: development (debug system calls present)\nmemory: 200 MiB usable\npaging: lower half unmapped\n\
                   paging: physmap aliases checked (21 pages)\ninit: all checks passed\n";
        let err = verdict(&boot, out, &RunEnd::Exited(EXIT_SUCCESS), &[]).unwrap_err();
        assert!(err.contains(NON_RAM_UNMAPPED), "{err}");
        // Contrôle sauté (adresse rangée dans la mémoire vive) : refusé
        // aussi, la carte d'OVMF ne la range jamais ainsi.
        let skipped = out.replace(
            "init: all checks passed",
            "paging: physmap non-RAM check skipped (0xa0000 listed as RAM)\ninit: all checks passed",
        );
        assert!(verdict(&boot, &skipped, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
        let checked = out.replace(
            "init: all checks passed",
            &format!("{NON_RAM_UNMAPPED}\n{USABLE_MAPPED}\nbootimg: 1 file, init 10256 bytes\ntime: utc 1796722784\nframes: 61000 free of 61000\ndma: 16 MiB at 0x1000000\nheap: ok\ntraps: ok\nioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)\ntsc: 3687 MHz, measured\napic: x2apic, timer 100 Hz\ntimer: 10 ticks\nsmp: 1 cpu online\nacpi: 9 tables copied for init (9464 bytes)\ndmesg: readable by init at index 8 (64 KiB)\nframebuffer: 1280x800, stride 1280, bgr at index 4\ndevices: ECAM 0xe0000000-0xf0000000 derivable (1 range), 2 reserved firmware ranges refused\ncaps: ok\ncpu: smep smap umip, xsave 832 bytes\ncpu: kpti off (rdcl_no)\nspec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune\nentry: ok\npcid: off\nuser: init entered at 120 ms\ninit: started\ninit: kept 0 start capabilities, closed 10\npcid: page removed while inactive unreadable after reload\nfault: faulty child killed alone, dead with vector 14 at its address\nsched: alternated 3 times\ntls: ok\nfpu: ok\nclock: utc 1796722784\nwait: deadline never early, waiters woken in order, thread ends notified\nidle: timer interrupts taken while the core rested\nfutex: 2 woken by one wake, refusals and deadline checked\nlazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces\nbig: 600-page seal resumed on WouldBlock, its death served in bounded steps\nresched: a lower band woke init, which ran before the caller resumed\ntree: kill took the subtree, granted handles used, a self-kill never resumed\norphan: a computing grandchild killed its parent, its loaded state forgotten at its end\nreap: a killed child died while another computed alone\ncalls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused\nping: sending 1\npong: received 1, replying 2\nping: received 2\ntransfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved\nsurface: one page shared by handle, read-only for the receiver, written by one and read live by the other\ndeath: server died holding 1 call (peer closed), 2 queued calls kept\ndestroy: 2 queued callers closed, 2 queued receivers refused\nmulti: 3 receivers served 30 calls\nnotify: interrupt woke server\ntimeout: ok\npeer: closed ok\nrevoke: 4 handles closed (1 queued), 1 queued call cancelled\nfast: 398 of 400 switches direct\nfast: 400 of 400 switches direct while a teardown had 23 steps left\nwindow: buffer outside its window refused\nuaf: last endpoint handle moved to a dying receiver, record held by the waiting caller\nlend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back\nsmp: 1 cpus serve threads\nspeedup: 1 threads ran a computation 100 hundredths as fast as one\nsmp: 20 passes of 2 threads x 20000 increments under a futex lock, none lost (0 waits)\nsmp: clock page never backwards over 10000 handoffs between two threads\nsmp: page unmapped while another thread read it: clean fault at its address, no stale read\nsmp: a process killed while its 1 threads computed ended, killed\nfault: exact instruction checked, unknown status pages refused\nfault: probe killed (page fault at 0x0)\nfault: probe killed (stack overflow at 0x503ffffff8)\nfault: probe killed (kernel read at 0xffffffff80000000, protection)\nfault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted\nvm: 100 MiB mapped, first and last page touched\nabi: hostile arguments refused\nacpi-ro: 9 tables copied, MADT local APIC at 0xfee00000, writable map refused\ndmesg-ro: 4000 bytes of kernel log read at index 8, live, writable map refused\nframebuffer-rw: 1280x800, first and last pixels written and read back\ninit: all checks passed\npcid: 1 reloads after an inactive unmap, all flushed\nphysmap: 2 large pages split by seals, 2 kernel frames"),
        );
        assert!(verdict(&boot, &checked, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
    }

    #[test]
    fn boot_scenario_forbids_the_menu() {
        let boot = named("boot");
        let out = BOOT_OUT;
        assert!(verdict(&boot, out, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        let with_menu = format!("Silex boot menu\n{out}");
        assert!(verdict(&boot, &with_menu, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    /// Relecture de 0.6.2 à 0.6.9, C1 : sans la ligne de la sonde `uaf:`,
    /// le scénario `boot` échoue.
    #[test]
    fn boot_scenario_requires_the_endpoint_to_outlive_its_last_handle() {
        let boot = named("boot");
        assert!(BOOT_OUT.contains(UAF_LINE));
        let without = BOOT_OUT.replace(UAF_LINE, "uaf: skipped");
        assert!(verdict(&boot, &without, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_err());
    }

    #[test]
    fn verdict_without_exit_code_accepts_a_match() {
        let s = refusal();
        let out = format!("{REFUSED}\n{RETURNED}");
        assert!(verdict(&s, &out, &RunEnd::Matched, &[]).is_ok());
        assert!(verdict(&s, "", &RunEnd::Matched, &[]).is_err());
    }

    #[test]
    fn the_wall_interval_runs_from_the_start_line_to_the_next_end_line() {
        use std::time::Instant;
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let out = "a\ntick-wall: start\nx\ntick-wall: 200 ticks\n";
        let stamps = [(0, ms(0)), (2, ms(1000)), (19, ms(2000)), (21, ms(3100))];
        let interval = |out, stamps: &[(usize, Instant)]| {
            wall_interval(out, stamps, TICK_WALL_START, &tick_wall_end())
        };
        assert_eq!(interval(out, &stamps), Some(Duration::from_millis(2100)));
        // Fin absente, ou seulement avant le début : pas d'intervalle.
        assert_eq!(interval("tick-wall: start\n", &stamps[..1]), None);
        let reversed = "tick-wall: 200 ticks\ntick-wall: start\n";
        assert_eq!(interval(reversed, &[(0, ms(0)), (21, ms(5))]), None);
    }

    #[test]
    fn the_tick_wall_scenario_times_200_ticks_against_the_host_clock() {
        use std::time::Instant;
        let s = named("tick-wall");
        assert_eq!(s.kernel_features, ["selftest-tick-wall"]);
        assert!(!s.serial, "bornes larges : pas besoin d'être seul");
        let wall = s.wall.clone().expect("tick-wall chronométré");
        // 200 battements à 100 Hz : 2 s. Une base de temps fausse d'un
        // facteur 1,5 (ou d'un quart en trop vite) sort des bornes.
        let expected = Duration::from_millis(WALL_CHECK_TICKS * 1000 / TICK_HZ);
        assert!(wall.min < expected && expected < wall.max);
        assert!(wall.max < expected * 3 / 2 + Duration::from_millis(1));
        assert!(wall.min > expected * 3 / 4);
        let t0 = Instant::now();
        let end = tick_wall_end();
        let out = format!("{TICK_WALL_START}\n{end}\n");
        let after = |ms| {
            [
                (0, t0),
                (TICK_WALL_START.len() + 1, t0 + Duration::from_millis(ms)),
            ]
        };
        assert!(check_wall(&s, &out, &after(2000)).is_ok());
        assert!(check_wall(&s, &out, &after(1500)).is_err());
        assert!(check_wall(&s, &out, &after(3100)).is_err());
        assert!(check_wall(&s, "", &[]).is_err());
        // Les deux lignes sont aussi des attentes ordinaires.
        assert!(s.expects.contains(&contains(TICK_WALL_START)));
        assert!(s.expects.contains(&contains(&end)));
        assert!(s.expects.contains(&contains("init: all checks passed")));
        // Aucun autre scénario n'est chronométré, sauf `diag-rest` (0.6.20) et
        // les échéances d'essai (0.42.0).
        let timed = ["tick-wall", "diag-rest", "trial-deadline", "trial-frozen"];
        for other in scenarios("1.2.3") {
            if !timed.contains(&other.name) {
                assert!(other.wall.is_none(), "{}", other.name);
                assert!(check_wall(&other, "", &[]).is_ok());
            }
        }
    }

    #[test]
    fn booting_scenarios_require_the_tsc_line() {
        for name in ["boot", "no-x2apic", "big-memory", "tick-wall"] {
            assert!(named(name).expects.contains(&TSC_LINE.clone()), "{name}");
        }
        assert!(TSC_LINE.matches("tsc: 3687 MHz, measured"));
        assert!(TSC_LINE.matches("tsc: 2400 MHz, cpuid (measured 2400 MHz)"));
        assert!(!TSC_LINE.matches("tsc: implausible"));
    }

    #[test]
    fn the_acpi_reserved_scenario_hides_the_acpi_regions_and_expects_a_full_boot() {
        let s = named("acpi-reserved");
        assert_eq!(s.boot_features, ["selftest-acpi-reserved"]);
        assert!(s.kernel_features.is_empty());
        let ok = "silex 1.2.3\nheap: ok\ntraps: ok\nioapic: 24 pins masked (1 IOAPIC, 0 found unmasked)\ntsc: 3687 MHz, measured\n\
                  apic: x2apic, timer 100 Hz\ntimer: 10 ticks\nsmp: 1 cpu online\nacpi: 9 tables copied for init (9464 bytes)\ndmesg: readable by init at index 8 (64 KiB)\nframebuffer: 1280x800, stride 1280, bgr at index 4\ndevices: ECAM 0xe0000000-0xf0000000 derivable (1 range), 2 reserved firmware ranges refused\ncaps: ok\ncpu: smep smap umip, xsave 832 bytes\ncpu: kpti off (rdcl_no)\nspec: v2 eibrs, ibpb on, stale immune, ret ok, bhi hw, ssb exposed, its immune\nentry: ok\npcid: off\nuser: init entered at 120 ms\ninit: started\npcid: page removed while inactive unreadable after reload\nfault: faulty child killed alone, dead with vector 14 at its address\nsched: alternated 3 times\ntls: ok\nfpu: ok\nclock: utc 1796722784\nwait: deadline never early, waiters woken in order, thread ends notified\nidle: timer interrupts taken while the core rested\nfutex: 2 woken by one wake, refusals and deadline checked\nlazy: 640 pages mapped in one call, taken on demand, protected and unmapped in pieces\nbig: 600-page seal resumed on WouldBlock, its death served in bounded steps\nresched: a lower band woke init, which ran before the caller resumed\ntree: kill took the subtree, granted handles used, a self-kill never resumed\norphan: a computing grandchild killed its parent, its loaded state forgotten at its end\nreap: a killed child died while another computed alone\ncalls: handles duplicated, described, destroyed; memory derived; DMA address; endpoint tag; MSI message; each refused\nping: sending 1\npong: received 1, replying 2\nping: received 2\ntransfer: 4 handles refused, then moved, rights reduced; a fifth refused, accept spent; reply handle refused, then moved\nsurface: one page shared by handle, read-only for the receiver, written by one and read live by the other\ndeath: server died holding 1 call (peer closed), 2 queued calls kept\ndestroy: 2 queued callers closed, 2 queued receivers refused\nmulti: 3 receivers served 30 calls\nnotify: interrupt woke server\ntimeout: ok\npeer: closed ok\nrevoke: 4 handles closed (1 queued), 1 queued call cancelled\nfast: 398 of 400 switches direct\nfast: 400 of 400 switches direct while a teardown had 23 steps left\nwindow: buffer outside its window refused\nuaf: last endpoint handle moved to a dying receiver, record held by the waiting caller\nlend: a lender's end reported at once (exit, panic, quota exhausted), lent handle refused with PeerClosed, borrower's mapping kept, every frame back\nsmp: 1 cpus serve threads\nspeedup: 1 threads ran a computation 100 hundredths as fast as one\nsmp: 20 passes of 2 threads x 20000 increments under a futex lock, none lost (0 waits)\nsmp: clock page never backwards over 10000 handoffs between two threads\nsmp: page unmapped while another thread read it: clean fault at its address, no stale read\nsmp: a process killed while its 1 threads computed ended, killed\nfault: exact instruction checked, unknown status pages refused\nfault: probe killed (page fault at 0x0)\nfault: probe killed (stack overflow at 0x503ffffff8)\nfault: probe killed (kernel read at 0xffffffff80000000, protection)\nfault: probe killed (invalid opcode with ac set), ac and non-canonical rsp spins interrupted\nvm: 100 MiB mapped, first and last page touched\nabi: hostile arguments refused\nacpi-ro: 9 tables copied, MADT local APIC at 0xfee00000, writable map refused\ndmesg-ro: 4000 bytes of kernel log read at index 8, live, writable map refused\nframebuffer-rw: 1280x800, first and last pixels written and read back\ninit: all checks passed\npcid: 1 reloads after an inactive unmap, all flushed\nphysmap: 2 large pages split by seals, 2 kernel frames\n";
        assert!(verdict(&s, ok, &RunEnd::Exited(EXIT_SUCCESS), &[]).is_ok());
        let refused = "silex 1.2.3\nheap: ok\ntraps: ok\n\
                       panic: acpi: table at 0x7fb7e014 not readable\n";
        assert!(verdict(&s, refused, &RunEnd::Exited(EXIT_FAILURE), &[]).is_err());
    }
}
