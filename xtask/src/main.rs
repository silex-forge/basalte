//! Commande `cargo xtask` : automatisation du dépôt Basalte.
#![forbid(unsafe_code)]

mod build;
mod changed;
mod check;
mod compose;
mod cores;
mod docs;
mod env;
mod galet;
mod manifest;
mod noc;
mod ovmf;
mod parallel;
mod qemu;
mod results;
mod runner;
mod scenario;
mod screen;
mod stddep;
mod timing;
mod version;

use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use build::{KernelImage, Package, Variant};
use env::QemuSettings;
use qemu::QemuCommand;
use runner::{Run, RunEnd, run_with_timeout};
use scenario::{
    Monitor, Scenario, check_bench, check_costs, check_ipc_bench, check_wall, scenarios, verdict,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_TIMEOUT_SECS: u64 = 60;
const USAGE: &str = "usage : cargo xtask <check [--changed [<git-ref>]]|build|run|test [--jobs <n>] [--slow|--list|<scénario>…]|dist|kernel <dossier>|image …|esp …|docs|no-c|std-dep|bump <X.Y.Z>>";

/// Code de sortie d'une commande dont l'erreur est un texte, affiché.
fn report(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("erreur : {err}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    // Panique = abandon (`panic = "abort"`) : ses descendants (cargo,
    // Miri, QEMU) seraient laissés sans parent ; ils sont tués d'abord.
    let report_panic = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = check::kill_descendants();
        report_panic(info);
    }));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("check") => return check::run(&args[1..]),
        Some("build") => build_esp(),
        Some("run") => run_window(),
        Some("test") => return test(&args[1..]),
        Some("dist") => dist(),
        Some("kernel") => match &args[1..] {
            [dir] => kernel_files(Path::new(dir)),
            _ => Err(io::Error::other("usage : cargo xtask kernel <dossier>")),
        },
        Some("image") => {
            return report(
                compose::image_request(&args[1..])
                    .map_err(|e| format!("{e}\n{}", compose::IMAGE_USAGE))
                    .and_then(|request| {
                        compose::write_image(&request, true)?;
                        println!("image de démarrage écrite : {}", request.out.display());
                        Ok(())
                    }),
            );
        }
        Some("esp") => {
            return report(
                compose::esp_request(&args[1..])
                    .map_err(|e| format!("{e}\n{}", compose::ESP_USAGE))
                    .and_then(|request| {
                        compose::write_esp(&request)?;
                        println!("ESP assemblée : {}", request.out.display());
                        Ok(())
                    }),
            );
        }
        Some("docs") => {
            return report(docs::run(&check::workspace_root()));
        }
        Some("no-c") => return report(noc::run()),
        Some("std-dep") => {
            let root = check::workspace_root();
            return report(stddep::run(&root, &build::target_dir()));
        }
        Some("bump") => {
            return report(match &args[1..] {
                [version] => version::bump(&check::workspace_root(), version).map(|written| {
                    for path in written {
                        println!("version écrite : {}", path.display());
                    }
                }),
                _ => Err("usage : cargo xtask bump <X.Y.Z>".to_string()),
            });
        }
        Some(other) => {
            eprintln!("commande inconnue : {other}");
            return ExitCode::FAILURE;
        }
        None => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("erreur : {err}");
            ExitCode::FAILURE
        }
    }
}

/// Le scénario `boot`, utilisé par `build`, `run` et `dist`.
fn boot_scenario() -> Scenario {
    scenarios(VERSION).remove(0)
}

/// Dossier de l'ESP de l'exécution vérifiée d'un scénario, sous le dossier
/// cible `target` : `<target>/esp/<nom>`.
fn scenario_esp_dir(target: &Path, scenario: &Scenario) -> PathBuf {
    target.join("esp").join(scenario.name)
}

/// Fichier des variables UEFI d'un scénario : `<target>/ovmf-vars-<nom>.fd`.
fn scenario_vars_file(target: &Path, scenario: &Scenario) -> PathBuf {
    target.join(format!("ovmf-vars-{}.fd", scenario.name))
}

/// Dossier de l'ESP de `build` et `run` : `<target>/run/esp`, hors de
/// `<target>/esp/`, pour qu'une fenêtre de `run` ouverte n'ait jamais sa
/// partition récrite par le scénario `boot` (ni l'inverse).
fn interactive_esp_dir(target: &Path) -> PathBuf {
    target.join("run").join("esp")
}

/// Fichier des variables UEFI de `run` : `<target>/run/ovmf-vars.fd`,
/// distinct de celui de chaque scénario.
fn interactive_vars_file(target: &Path) -> PathBuf {
    target.join("run").join("ovmf-vars.fd")
}

/// Compile le noyau d'un scénario, assemble son ESP dans `esp_dir`.
fn build_scenario_esp(scenario: &Scenario, esp_dir: &Path, boot: &[u8]) -> io::Result<PathBuf> {
    let kernel = build::build_kernel(scenario.kernel_features)?;
    let image = build::build_boot_image(true)?;
    build::assemble_esp(esp_dir, boot, &kernel, scenario.kernel_image, &image)
}

/// Remplace `dst` par une copie de `src`, inscriptible par son propriétaire
/// (le modèle installé est souvent en lecture seule).
fn fresh_vars_copy(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::remove_file(dst) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    fs::copy(src, dst)?;
    let mut permissions = fs::metadata(dst)?.permissions();
    permissions.set_mode(permissions.mode() | 0o200);
    fs::set_permissions(dst, permissions)
}

/// Micrologiciel OVMF d'un scénario : code et copie neuve des variables,
/// partagée par toutes les exécutions du scénario.
struct Firmware {
    code: PathBuf,
    vars: PathBuf,
}

/// Micrologiciel d'après les réglages validés `settings`, avec une copie
/// neuve des variables dans `vars` (dossier parent créé au besoin).
fn firmware(settings: &QemuSettings, vars: PathBuf) -> io::Result<Firmware> {
    if let Some(dir) = vars.parent() {
        fs::create_dir_all(dir)?;
    }
    fresh_vars_copy(&settings.ovmf.vars, &vars)?;
    Ok(Firmware {
        code: settings.ovmf.code.clone(),
        vars,
    })
}

/// Vrai si l'hôte est lui-même une machine virtuelle
/// (`scenario::host_is_virtual` sur `/proc/cpuinfo` ; illisible : non).
fn host_is_virtual() -> bool {
    fs::read_to_string("/proc/cpuinfo").is_ok_and(|info| scenario::host_is_virtual(&info))
}

/// Vrai si QEMU sera accéléré par KVM : `/dev/kvm` s'ouvre en écriture et
/// `BASALTE_NO_KVM` (déjà validée dans `settings`) ne l'écarte pas.
fn kvm_enabled(settings: &QemuSettings) -> bool {
    let kvm_usable = fs::OpenOptions::new().write(true).open("/dev/kvm").is_ok();
    qemu::use_kvm(settings.tcg_forced, kvm_usable)
}

/// Machine virtuelle demandée à QEMU : mémoire en Mio (`-m`), propriétés
/// ajoutées au modèle de processeur (`-cpu`) et processeurs (`-smp`,
/// vide : un seul).
#[derive(Clone, Copy)]
struct Machine {
    memory_mib: u32,
    cpu_flags: &'static [&'static str],
    smp: &'static str,
    machine: &'static str,
    devices: &'static [&'static str],
}

impl Machine {
    /// La machine de `build` et `run` : mémoire commune, un processeur.
    const PLAIN: Self = Self {
        memory_mib: qemu::MEMORY_MIB,
        cpu_flags: &[],
        smp: "",
        machine: "",
        devices: &[],
    };
}

/// Commande QEMU démarrant `esp` avec `firmware` sur la machine `machine` ;
/// KVM s'il est utilisable et que `BASALTE_NO_KVM` ne l'écarte pas
/// (`kvm_enabled`).
fn qemu_command(
    settings: &QemuSettings,
    firmware: &Firmware,
    esp: &Path,
    headless: bool,
    machine: Machine,
    monitor: bool,
) -> Command {
    let qemu = QemuCommand::new(&firmware.code, &firmware.vars, esp)
        .headless(headless)
        .kvm(kvm_enabled(settings))
        .memory_mib(machine.memory_mib)
        .cpu_flags(machine.cpu_flags)
        .smp(machine.smp)
        .machine(machine.machine)
        .devices(machine.devices)
        .monitor(monitor);
    let mut cmd = check::root_command("qemu-system-x86_64");
    cmd.args(qemu.args());
    cmd
}

/// Rapport d'échec : raison, délai éventuel et sortie série complète.
fn failure_report(reason: &str, end: RunEnd, output: &str, timeout: Duration) -> String {
    let timed_out = if end == RunEnd::TimedOut {
        format!(" (délai : {} s)", timeout.as_secs())
    } else {
        String::new()
    };
    format!("{reason}{timed_out}\n--- sortie série ---\n{output}--- fin ---")
}

/// `build` : le chargeur et le noyau du scénario `boot`, assemblés dans
/// l'ESP propre à `build` et `run` (`interactive_esp_dir`).
fn build_esp() -> io::Result<()> {
    let boot = build::build_boot(&[])?;
    let esp_dir = interactive_esp_dir(&build::target_dir());
    let esp = build_scenario_esp(&boot_scenario(), &esp_dir, &boot)?;
    println!("ESP assemblée : {}", esp.display());
    Ok(())
}

/// `kernel <dossier>` : le noyau et l'image de démarrage que démarrent les
/// scénarios (noyau sans fonctionnalité d'autotest, appels de
/// développement compris ; image de l'`init` de test), écrits dans
/// `<dossier>/kernel.elf` et `<dossier>/boot.img`. C'est ce que prend le
/// banc d'un chargeur (Galet) pour démarrer le vrai noyau à une révision
/// donnée de Basalte, sans rien savoir de sa construction.
fn kernel_files(dir: &Path) -> io::Result<()> {
    let kernel = build::build_kernel(&[])?;
    let image = build::build_boot_image(true)?;
    fs::create_dir_all(dir)?;
    for (name, bytes) in [("kernel.elf", &kernel), ("boot.img", &image)] {
        let path = dir.join(name);
        fs::write(&path, bytes)?;
        println!("écrit : {}", path.display());
    }
    Ok(())
}

/// `run` : scénario `boot` avec fenêtre, sortie série sur le terminal, dans
/// l'ESP et avec les variables propres à `build` et `run`. Les variables
/// `BASALTE_*` sont validées avant toute compilation.
fn run_window() -> io::Result<()> {
    let settings = env::process_qemu_settings(false).map_err(io::Error::other)?;
    let boot = build::build_boot(&[])?;
    let target = build::target_dir();
    let esp = build_scenario_esp(&boot_scenario(), &interactive_esp_dir(&target), &boot)?;
    let firmware = firmware(&settings, interactive_vars_file(&target))?;
    let status = qemu_command(&settings, &firmware, &esp, false, Machine::PLAIN, false).status()?;
    println!("QEMU terminé ({status})");
    Ok(())
}

/// Variable d'environnement du délai de chaque exécution de QEMU.
pub const ENV_TEST_TIMEOUT: &str = "BASALTE_TEST_TIMEOUT";

/// Délai de chaque exécution de QEMU d'après `raw`, valeur de
/// `BASALTE_TEST_TIMEOUT` : absente ou vide, 60 s ; sinon un nombre entier de
/// secondes supérieur à zéro. Toute autre valeur (`0`, texte, nombre négatif
/// ou décimal, blancs) est une erreur qui la cite, jamais remplacée en
/// silence par le défaut.
pub fn parse_timeout(raw: Option<&str>) -> Result<Duration, String> {
    let secs = match raw {
        None | Some("") => DEFAULT_TIMEOUT_SECS,
        Some(value) => match value.parse::<u64>() {
            Ok(secs) if secs > 0 && value.bytes().all(|b| b.is_ascii_digit()) => secs,
            _ => {
                return Err(format!(
                    "{ENV_TEST_TIMEOUT} vaut « {value} » : un nombre entier de \
                     secondes supérieur à zéro est attendu (défaut : \
                     {DEFAULT_TIMEOUT_SECS})"
                ));
            }
        },
    };
    Ok(Duration::from_secs(secs))
}

/// Ce que demande `cargo xtask test` d'après ses arguments.
#[derive(Debug)]
enum TestRequest {
    /// `--list` : afficher chaque scénario, son objet et s'il est lent.
    List,
    /// Exécuter ces scénarios, comptés rendus dans cet ordre, avec `jobs`
    /// tâches au plus (`--jobs`) ; `None` : `BASALTE_TEST_JOBS` ou le défaut.
    Run {
        selected: Vec<Scenario>,
        jobs: Option<usize>,
    },
}

/// Requête de `test <args>` parmi les scénarios `all` : rien, tous les
/// scénarios sauf les lents ; `--slow`, tous, lents compris ; `--list`, la
/// liste ; sinon des noms de scénarios (lents compris), comptés rendus dans
/// l'ordre donné, chacun une fois. `--jobs <n>`, en tête, fixe le nombre de
/// scénarios exécutés en même temps (sauf avec `--list`). Un nom inconnu
/// est une erreur qui donne les noms valides ; `--slow` et `--list` ne se
/// combinent avec rien d'autre que `--jobs`.
fn test_request(args: &[String], all: Vec<Scenario>) -> Result<TestRequest, String> {
    let (jobs, args) = match args {
        [flag, value, rest @ ..] if flag == "--jobs" => {
            (Some(parallel::parse_jobs("--jobs", value)?), rest)
        }
        [flag] if flag == "--jobs" => {
            return Err("--jobs attend un nombre de tâches : --jobs <n>".to_string());
        }
        _ => (None, args),
    };
    let run = |selected| Ok(TestRequest::Run { selected, jobs });
    match args {
        [] => return run(all.into_iter().filter(|s| !s.slow).collect()),
        [flag] if flag == "--slow" => return run(all),
        [flag] if flag == "--list" && jobs.is_none() => return Ok(TestRequest::List),
        _ => {}
    }
    if let Some(option) = args.iter().find(|a| a.starts_with('-')) {
        return Err(format!(
            "option de test refusée : « {option} » (seules --slow ou --list, \
             employées seules, sont admises, --slow éventuellement après \
             --jobs <n> ; sinon des noms de scénarios)"
        ));
    }
    let mut selected: Vec<Scenario> = Vec::new();
    for name in args {
        if selected.iter().any(|s| s.name == name) {
            continue;
        }
        match all.iter().find(|s| s.name == name) {
            Some(scenario) => selected.push(scenario.clone()),
            None => {
                let valid: Vec<&str> = all.iter().map(|s| s.name).collect();
                return Err(format!(
                    "scénario inconnu : « {name} » ; scénarios valides : {}",
                    valid.join(", ")
                ));
            }
        }
    }
    run(selected)
}

/// Lignes de `test --list` : nom, `lent` ou `normal`, objet, en colonnes.
fn list_lines(all: &[Scenario]) -> Vec<String> {
    let width = all.iter().map(|s| s.name.len()).max().unwrap_or(0);
    all.iter()
        .map(|s| {
            let speed = if s.slow { "lent" } else { "normal" };
            format!("{:width$}  {speed:6}  {}", s.name, s.purpose)
        })
        .collect()
}

/// Artefacts des variantes compilées pour les scénarios choisis, avant
/// qu'aucun ne démarre (`build_variants`).
struct Artifacts {
    built: Vec<(Variant, Vec<u8>)>,
    /// Une seule compilation de chaque image de démarrage demandée.
    images: Vec<(KernelImage, Vec<u8>)>,
}

impl Artifacts {
    /// Artefact de `package` compilé avec `features`.
    fn get(&self, package: Package, features: &[&'static str]) -> Result<&[u8], String> {
        let wanted = Variant::new(package, features);
        self.built
            .iter()
            .find(|(variant, _)| *variant == wanted)
            .map(|(_, bytes)| bytes.as_slice())
            .ok_or_else(|| format!("variante non construite : {}", wanted.describe()))
    }
}

/// Compile les variantes des scénarios `selected` sans rien afficher : celles qui
/// partagent un dossier cible l'une après l'autre, les dossiers en même
/// temps (`build::build_chains`) ; puis une ligne de bilan avec la durée.
/// En cas d'échec, chaque erreur avec toute la sortie de cargo.
fn build_variants(selected: &[Scenario]) -> Result<Artifacts, Vec<String>> {
    let start = Instant::now();
    let variants = scenario::variants(selected);
    let mut images = Vec::new();
    for kind in selected.iter().map(|s| s.kernel_image) {
        if !images.iter().any(|(k, _)| *k == kind) {
            let image = kind
                .build_image()
                .map_err(|e| vec![format!("image de démarrage {kind:?} : {e}")])?;
            images.push((kind, image));
        }
    }
    let chains = build::build_chains(&build::target_dir(), &variants);
    let flags = vec![(false, false); chains.len()];
    let build_chain = |chain: &Vec<Variant>| {
        chain
            .iter()
            .map(|variant| (variant.clone(), build::build_variant(variant)))
            .collect::<Vec<_>>()
    };
    let mut built = Vec::new();
    let mut errors = Vec::new();
    parallel::run_in_order(
        &chains,
        &parallel::schedule(&flags),
        chains.len(),
        &build_chain,
        &mut |_, results| {
            for (variant, result) in results {
                match result {
                    Ok(bytes) => built.push((variant, bytes)),
                    Err(err) => errors.push(format!("{} : {err}", variant.describe())),
                }
            }
        },
    );
    if !errors.is_empty() {
        return Err(errors);
    }
    let plural = if variants.len() > 1 { "s" } else { "" };
    println!(
        "{} variante{plural} compilée{plural} ({})",
        variants.len(),
        timing::seconds(start.elapsed())
    );
    Ok(Artifacts { built, images })
}

/// Exécute un scénario et rend son verdict (avec la sortie en cas d'échec).
/// L'exécution vérifiée a le délai propre du scénario s'il est plus long
/// que `timeout`. Les binaires viennent de `artifacts`, compilés d'avance.
fn run_scenario(
    settings: &QemuSettings,
    scenario: &Scenario,
    artifacts: &Artifacts,
    timeout: Duration,
) -> Result<Vec<String>, String> {
    // L'accélération n'est exigée que si l'hôte peut la donner (0.17.1).
    let (scenario, speedup_note) = scenario_for_host(scenario, kvm_enabled(settings));
    let scenario = &scenario;
    let target = build::target_dir();
    let firmware =
        firmware(settings, scenario_vars_file(&target, scenario)).map_err(|e| e.to_string())?;
    let boot = artifacts.get(Package::Boot, scenario.boot_features)?;
    let kernel = artifacts.get(
        scenario.kernel_image.kernel_package(),
        scenario.kernel_features,
    )?;
    let (_, image) = artifacts
        .images
        .iter()
        .find(|(kind, _)| *kind == scenario.kernel_image)
        .ok_or_else(|| format!("image absente : {:?}", scenario.kernel_image))?;
    let esp_dir = scenario_esp_dir(&target, scenario);
    let esp = build::assemble_esp(&esp_dir, boot, kernel, scenario.kernel_image, image)
        .map_err(|e| e.to_string())?;
    let cmd = qemu_command(
        settings,
        &firmware,
        &esp,
        true,
        Machine {
            memory_mib: scenario.memory_mib,
            cpu_flags: scenario.cpu_flags,
            smp: scenario.smp,
            machine: scenario.machine,
            devices: scenario.devices,
        },
        scenario.uses_monitor(),
    );
    let timeout = scenario.timeout.map_or(timeout, |own| own.max(timeout));
    // Capture de l'écran, à côté de l'ESP du scénario ; celle d'une
    // exécution précédente ne doit pas tenir lieu de la nouvelle.
    let shot = esp_dir.with_extension("ppm");
    if scenario.screen.is_some() {
        match std::fs::remove_file(&shot) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(format!("{} : {e}", shot.display()));
            }
            _ => {}
        }
    }
    let inputs = scenario.inputs_with_capture(&shot);
    let mut monitor = Monitor::new(scenario);
    let Run {
        end,
        output,
        sent_at,
        stamps,
    } = run_with_timeout(cmd, timeout, &inputs, &mut |line| monitor.line(line))
        .map_err(|e| format!("lancement de QEMU impossible : {e}"))?;
    verdict(scenario, &output, &end, &sent_at)
        .and_then(|()| check_wall(scenario, &output, &stamps))
        .and_then(|()| match &scenario.screen {
            Some(check) => screen::check_screen_file(&shot, &output, check),
            None => Ok(()),
        })
        .and_then(|()| check_costs(scenario, &output, kvm_enabled(settings)))
        .and_then(|()| check_bench(scenario, &output, kvm_enabled(settings), host_is_virtual()))
        .and_then(|()| check_ipc_bench(scenario, &output, kvm_enabled(settings), host_is_virtual()))
        .and_then(|()| scenario::time_limits(&output, host_is_virtual()))
        .map(|limits_note| {
            let mut measures = measure_lines(&output);
            measures.extend(speedup_note);
            measures.extend(limits_note);
            measures.extend(scenario::coarse_note(&output));
            measures
        })
        .map_err(|reason| failure_report(&reason, end, &output, timeout))
}

/// Pourquoi les échéances fines ne peuvent pas exister ici
/// (`scenario::no_fine_deadlines`) : QEMU est lancé sans machine utile, le
/// temps qu'il dise ce que l'hôte n'offre pas. S'il ne se lance pas, rien
/// n'est sauté : les scénarios échoueront d'eux-mêmes.
fn no_fine_deadlines(settings: &QemuSettings) -> Option<&'static str> {
    let kvm = kvm_enabled(settings);
    let mut warnings = String::new();
    if kvm {
        let mut cmd = check::root_command("qemu-system-x86_64");
        cmd.args(["-machine", "q35", "-accel", "kvm"]);
        cmd.args(["-cpu", "host,+invtsc,+arat"]);
        cmd.args(["-nodefaults", "-display", "none", "-S"]);
        // `quit` est lu dès que la machine est construite.
        cmd.args(["-monitor", "stdio"]);
        cmd.stdin(Stdio::piped()).stdout(Stdio::null());
        cmd.stderr(Stdio::piped());
        if let Ok(mut child) = cmd.spawn() {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(b"quit\n");
            }
            if let Ok(done) = child.wait_with_output() {
                warnings = String::from_utf8_lossy(&done.stderr).into_owned();
            }
        }
    }
    scenario::no_fine_deadlines(kvm, &warnings)
}

/// `scenario` tel qu'il sera vérifié ici (`scenario::with_speedup`), et la
/// ligne à afficher sous lui si l'accélération qu'il exige ne l'est plus.
/// Les cœurs libres ne sont mesurés (un quart de seconde) que sous KVM et
/// pour un scénario qui exige l'accélération.
fn scenario_for_host(scenario: &Scenario, kvm: bool) -> (Scenario, Option<String>) {
    if !scenario::demands_speedup(scenario) {
        return (scenario.clone(), None);
    }
    let cpus = scenario::simulated_cpus(scenario);
    let free = if kvm { free_physical_cores() } else { 0 };
    let required = cores::speedup_required(kvm, free, cpus);
    let note = (!required).then(|| cores::speedup_note(kvm, free, cpus));
    (scenario::with_speedup(scenario.clone(), required), note)
}

/// Cœurs physiques libres pour ce processus : processeurs permis
/// (`/proc/self/status`), inactifs à 80 % au moins pendant un quart de
/// seconde (`/proc/stat`), groupés par cœur (`thread_siblings_list`).
/// Une lecture impossible : aucun.
fn free_physical_cores() -> usize {
    let read = |path: &str| fs::read_to_string(path).ok();
    let Some(allowed) = read("/proc/self/status").and_then(|s| cores::allowed_cpus(&s)) else {
        return 0;
    };
    let Some(before) = read("/proc/stat") else {
        return 0;
    };
    std::thread::sleep(Duration::from_millis(250));
    let Some(after) = read("/proc/stat") else {
        return 0;
    };
    let idle = cores::idle_cpus(&cores::cpu_times(&before), &cores::cpu_times(&after));
    cores::free_physical_cores(&allowed, &idle, |cpu| {
        read(&format!(
            "/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list"
        ))
    })
}

/// `test <args>` : liste les scénarios, ou exécute ceux que désignent les
/// arguments (`test_request`).
fn test(args: &[String]) -> ExitCode {
    match test_request(args, scenarios(VERSION)) {
        Ok(TestRequest::List) => {
            for line in list_lines(&scenarios(VERSION)) {
                println!("{line}");
            }
            ExitCode::SUCCESS
        }
        Ok(TestRequest::Run { selected, jobs }) => {
            // `BASALTE_TEST_SMP=<n>` : chaque scénario sans `-smp` passe sur
            // `n` processeurs (0.16.0, les fils répartis sur tous les cœurs).
            let selected = match parse_test_smp(std::env::var("BASALTE_TEST_SMP").ok().as_deref()) {
                Ok(Some(n)) => selected
                    .into_iter()
                    .map(|s| scenario::on_cpus(s, n))
                    .collect(),
                Ok(None) => selected,
                Err(err) => {
                    eprintln!("erreur : {err}");
                    return ExitCode::FAILURE;
                }
            };
            test_scenarios(&selected, jobs)
        }
        Err(err) => report(Err(err)),
    }
}

/// `BASALTE_TEST_SMP` (0.16.0) : absente ou vide, rien ; sinon un nombre
/// de processeurs de 1 à 16 (`basalte_cap::CPUS`), écrit en chiffres
/// seuls, rendu tel quel pour `-smp`.
fn parse_test_smp(value: Option<&str>) -> Result<Option<&'static str>, String> {
    const CPUS: [&str; 16] = [
        "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
    ];
    match value {
        None | Some("") => Ok(None),
        Some(v) => CPUS
            .iter()
            .find(|&&c| c == v)
            .map(|&c| Some(c))
            .ok_or_else(|| {
                format!(
                    "BASALTE_TEST_SMP vaut « {v} » : un nombre de processeurs de 1 à 16 est attendu"
                )
            }),
    }
}

/// Ligne de résultat du scénario `name`, avec sa durée `elapsed`
/// (compilations, inscription et exécution vérifiée comprises) :
/// `scénario <nom> ... ok (<durée>)`, suivie des lignes de mesure du
/// scénario réussi ([`measure_lines`]), chacune décalée de deux espaces ;
/// ou `… FAILED (<durée>) : <raison>`.
fn scenario_line(name: &str, result: &Result<Vec<String>, String>, elapsed: Duration) -> String {
    let elapsed = timing::seconds(elapsed);
    match result {
        Ok(measures) => {
            let mut line = format!("scénario {name} ... ok ({elapsed})");
            for measure in measures {
                line.push_str("\n  ");
                line.push_str(measure);
            }
            line
        }
        Err(reason) => format!("scénario {name} ... FAILED ({elapsed}) : {reason}"),
    }
}

/// Débuts des lignes de mesure qu'un scénario réussi montre sous sa ligne :
/// coût des primitives, mesures d'`init`, décomposition du noyau,
/// aller-retour des messages, tempête d'une ligne coincée (0.6.6).
const MEASURE_PREFIXES: [&str; 14] = [
    "ioports: 1 ms delay, best ",
    "spec: cost ",
    "bench: ",
    "trace: ",
    "ipc: ",
    "irq-storm: stuck line ",
    // Temps du démarrage jusqu'à `init`, et temps passé à dessiner à
    // l'écran (0.6.19) : sous chaque scénario réussi.
    "user: init entered at ",
    "device-window: 128 KiB written in ",
    "screen: handed to a service",
    // Accélération d'un calcul réparti sur les cœurs (0.16.0).
    "speedup: ",
    // Passage à l'échelle du tas (0.33.2) : temps et appels au noyau.
    "heap-scale: ",
    // Retard des échéances (0.39.0).
    "deadline-lag: ",
    // Pages découpées du tas d'un pilote (relecture de f7c47dc) : le
    // surplus mesuré contre la limite écrite.
    "heap-tight: one thread",
    // Pile atteinte sur chacun des autres cœurs (0.25.0).
    "stack: cpu ",
];

/// Lignes de mesure de la sortie `output`, dans leur ordre.
fn measure_lines(output: &str) -> Vec<String> {
    output
        .lines()
        .filter(|line| MEASURE_PREFIXES.iter().any(|p| line.starts_with(p)))
        .map(str::to_string)
        .collect()
}

/// Exécute `selected` sans s'arrêter au premier échec, `jobs` scénarios
/// au plus en même temps (`--jobs`, sinon `BASALTE_TEST_JOBS`, sinon
/// `parallel::default_jobs`), les scénarios `serial` seuls ; une ligne par
/// scénario, dans l'ordre de `selected`.
fn test_scenarios(selected: &[Scenario], jobs: Option<usize>) -> ExitCode {
    // Toutes les variables `BASALTE_*` d'abord : une valeur refusée arrête
    // tout avant de compiler.
    let settings = match env::process_qemu_settings(true) {
        Ok(settings) => settings,
        Err(err) => {
            eprintln!("erreur : {err}");
            return ExitCode::FAILURE;
        }
    };
    let timeout = settings
        .timeout
        .unwrap_or(Duration::from_secs(DEFAULT_TIMEOUT_SECS));
    let jobs = jobs
        .or(settings.jobs)
        .unwrap_or_else(|| parallel::host_default_jobs(u64::from(qemu::MEMORY_MIB)));
    let mut skipped = 0;
    let mut played = selected.to_vec();
    if selected.iter().any(scenario::needs_fine_deadlines)
        && let Some(why) = no_fine_deadlines(&settings)
    {
        played.retain(|s| !scenario::needs_fine_deadlines(s));
        skipped = selected.len() - played.len();
        for s in selected
            .iter()
            .filter(|s| scenario::needs_fine_deadlines(s))
        {
            println!("scénario {} ... sauté : {why}", s.name);
        }
    }
    let selected = played.as_slice();
    if selected.is_empty() {
        println!("aucun scénario joué, {skipped} sauté(s)");
        return ExitCode::SUCCESS;
    }
    let beside = selected.iter().filter(|s| s.slow && !s.serial).count();
    println!("{}", jobs_line(selected.len(), jobs, beside));
    if kvm_enabled(&settings) && host_is_virtual() {
        println!("{}", scenario::NESTED_NOTE);
    }
    // Toutes les variantes d'abord, en même temps : aucun scénario ne
    // compile, et une compilation en échec arrête tout avant QEMU.
    let artifacts = match build_variants(selected) {
        Ok(artifacts) => artifacts,
        Err(errors) => {
            for err in &errors {
                eprintln!("erreur : {err}");
            }
            eprintln!(
                "{} compilation(s) en échec : aucun scénario lancé",
                errors.len()
            );
            return ExitCode::FAILURE;
        }
    };
    let flags: Vec<(bool, bool)> = selected.iter().map(|s| (s.slow, s.serial)).collect();
    let run = |scenario: &Scenario| {
        let start = Instant::now();
        let result =
            scenario::best_bench_of(|| run_scenario(&settings, scenario, &artifacts, timeout));
        (result, start.elapsed())
    };
    let mut failed = 0;
    parallel::run_in_order(
        selected,
        &parallel::schedule(&flags),
        jobs,
        &run,
        &mut |index, (result, elapsed)| {
            if result.is_err() {
                failed += 1;
            }
            println!("{}", scenario_line(selected[index].name, &result, elapsed));
        },
    );
    if skipped != 0 {
        println!("{skipped} scénario(s) sauté(s), non éprouvés ici");
    }
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        eprintln!("{failed} scénario(s) en échec");
        ExitCode::FAILURE
    }
}

/// Première ligne de `test` : nombre de scénarios et de tâches.
fn jobs_line(scenarios: usize, jobs: usize, slow: usize) -> String {
    let plural = |n: usize| if n > 1 { "s" } else { "" };
    let beside = if slow > 0 {
        format!(", et {slow} lent{} à côté", plural(slow))
    } else {
        String::new()
    };
    format!(
        "{scenarios} scénario{}, {jobs} à la fois au plus{beside}",
        plural(scenarios)
    )
}

/// `dist` : archive d'une ESP de Silex dans `target/dist/`.
///
/// Le chargeur et le noyau sont compilés ici même, sans fonctionnalité,
/// juste avant l'archivage : leurs artefacts sont ceux du dossier des
/// constructions simples, qu'aucune variante n'écrit
/// (`build::variant_target_dir`). L'ESP est assemblée dans
/// `target/dist/esp`, que seul `dist` écrit, puis relue : si elle n'est pas
/// exactement ces deux binaires et l'image de démarrage, rien n'est archivé. L'archive contient
/// cette ESP, les licences, `README.md`, `CHANGELOG.md`,
/// `docs/dependencies.md`, le manuel, la conception et les plans
/// (`build::create_archive`) ; elle est reproductible, chaque entrée datée
/// du commit `HEAD` (`build::head_commit_time`). Un arbre de travail qui
/// diffère de `HEAD` (fichier suivi modifié, ou nouveau fichier non
/// ignoré) est refusé avant toute construction (`refuse_dirty_tree`) :
/// même commit, même archive.
fn dist() -> io::Result<()> {
    let root = check::workspace_root();
    refuse_dirty_tree(&root).map_err(|err| io::Error::other(format!("archive refusée : {err}")))?;
    let boot = build::build_boot(&[])?;
    let kernel = build::build_release_kernel()?;
    let image = build::build_dist_boot_image(true)?;
    let dist_dir = build::target_dir().join("dist");
    let esp = build::assemble_esp(
        &dist_dir.join("esp"),
        &boot,
        &kernel,
        build::KernelImage::Built,
        &image,
    )?;
    build::verify_plain_esp(&esp, &boot, &kernel, &image)
        .and_then(|()| build::verify_anonymous("EFI/BOOT/BOOTX64.EFI", &boot))
        .and_then(|()| build::verify_anonymous("silex/kernel.elf", &kernel))
        .and_then(|()| build::verify_anonymous("silex/boot.img", &image))
        .and_then(|()| build::verify_not_test_build("EFI/BOOT/BOOTX64.EFI", &boot))
        .and_then(|()| build::verify_not_test_build("silex/kernel.elf", &kernel))
        .and_then(|()| build::verify_not_test_build("silex/boot.img", &image))
        .map_err(|err| io::Error::other(format!("archive refusée : {err}")))?;
    let archive = dist_dir.join(format!("basalte-{VERSION}-esp.tar.gz"));
    build::create_archive(&archive, &esp, &root, build::head_commit_time())?;
    println!("archive : {}", archive.display());
    Ok(())
}

/// Refus de `dist` quand l'arbre de travail du dépôt `root` diffère de
/// `HEAD` : fichier suivi modifié ou nouveau fichier non ignoré
/// (`changed::changed_files`, décision de `dirty_tree_refusal`). Une erreur
/// de git est un refus, jamais un succès silencieux.
fn refuse_dirty_tree(root: &Path) -> Result<(), String> {
    changed::changed_files(root, "HEAD").and_then(|changed| dirty_tree_refusal(&changed))
}

/// Refus de `dist` quand l'arbre de travail diffère de `HEAD` : `changed`
/// liste les fichiers modifiés (suivis) ou nouveaux (non ignorés). Une
/// archive doit être celle d'un commit : même commit, même archive.
fn dirty_tree_refusal(changed: &[String]) -> Result<(), String> {
    const NAMED: usize = 5;
    if changed.is_empty() {
        return Ok(());
    }
    let mut names = changed
        .iter()
        .take(NAMED)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    if changed.len() > NAMED {
        names.push_str(&format!(" et {} autres", changed.len() - NAMED));
    }
    Err(format!(
        "arbre de travail modifié ({} fichier{} : {names}) ; une archive doit être celle \
         d'un commit : validez ou mettez de côté ces changements, puis relancez",
        changed.len(),
        if changed.len() > 1 { "s" } else { "" }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compile le noyau, `init` et les sondes : lent la première fois.
    /// `BASALTE_TEST_SMP` : 1 à 16 en chiffres seuls, sinon refusée.
    #[test]
    fn test_smp_takes_one_to_sixteen_processors() {
        assert_eq!(parse_test_smp(None), Ok(None));
        assert_eq!(parse_test_smp(Some("")), Ok(None));
        assert_eq!(parse_test_smp(Some("1")), Ok(Some("1")));
        assert_eq!(parse_test_smp(Some("16")), Ok(Some("16")));
        for bad in ["0", "17", "04", "+4", "4 ", "quatre"] {
            assert!(parse_test_smp(Some(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn kernel_writes_the_kernel_and_the_boot_image_a_loader_bench_starts() {
        let dir = std::env::temp_dir().join(format!("basalte-xtask-kernel-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        kernel_files(&dir.join("out")).unwrap();
        let kernel = fs::read(dir.join("out/kernel.elf")).unwrap();
        let image = fs::read(dir.join("out/boot.img")).unwrap();
        assert!(basalte_elf::ElfFile::parse(&kernel).is_ok());
        assert_eq!(kernel, build::build_kernel(&[]).unwrap());
        assert_eq!(image, build::build_boot_image(false).unwrap());
        // Jalon 1.7 : `init` d'abord (le noyau lance l'entrée 0), puis les
        // sondes, puis le manifeste compilé qu'`init` relit tel quel.
        let parsed = basalte_bootimg::Image::parse(&image).unwrap();
        let names: Vec<&str> = (0..parsed.len())
            .map(|i| parsed.entry(i).unwrap().name)
            .collect();
        assert_eq!(names, ["init", "probes", manifest::ENTRY]);
        let table = parsed.bytes(&parsed.find(manifest::ENTRY).unwrap());
        let read = basalte_manifest::Manifest::read(table).unwrap();
        assert_eq!(read.services()[0].source(), "probes");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dist_runs_the_same_init_with_only_the_screen_service() {
        let dist = build::build_dist_boot_image(false).unwrap();
        let probes = build::build_boot_image(false).unwrap();
        let image = basalte_bootimg::Image::parse(&dist).unwrap();
        let debug = basalte_bootimg::Image::parse(&probes).unwrap();
        assert_eq!(image.len(), 3);
        assert_eq!(
            image.bytes(&image.entry(0).unwrap()),
            debug.bytes(&debug.entry(0).unwrap())
        );
        assert!(image.find("status").is_some());
        let manifest =
            basalte_manifest::Manifest::read(image.bytes(&image.find(manifest::ENTRY).unwrap()))
                .unwrap();
        let [status] = manifest.services() else {
            panic!("seul status est livré")
        };
        assert_eq!(status.source(), "status");
        assert_eq!(status.caps(), &[basalte_manifest::Cap::Framebuffer]);
        assert!(status.check);
        assert_eq!(manifest.restartable(), 0);
        build::verify_not_test_build("boot.img", &dist).unwrap();
        let checks = build::build_dist_checks_image(false).unwrap();
        assert!(build::verify_not_test_build("boot.img", &checks).is_err());
    }

    #[test]
    fn dist_refuses_a_kernel_built_with_a_protection_test_feature() {
        let mut binary = b"\x7fELF....".to_vec();
        assert!(build::verify_not_test_build("k", &binary).is_ok());
        binary.extend_from_slice(build::TEST_BUILD_MARKER);
        let err = build::verify_not_test_build("k", &binary).unwrap_err();
        assert!(err.to_string().contains("test-kpti-on"), "{err}");
        let debug = b"\x7fELF....BASALTE-TEST-BUILD: debug syscalls".to_vec();
        let err = build::verify_not_test_build("k", &debug).unwrap_err();
        assert!(err.to_string().contains("debug-syscalls"), "{err}");
    }

    #[test]
    fn dist_refuses_a_galet_test_loader() {
        // Le chargeur vient de Galet : sa marque de test est la sienne.
        let loader = b"MZ....GALET-TEST-BUILD: test loader".to_vec();
        let err = build::verify_not_test_build("EFI/BOOT/BOOTX64.EFI", &loader).unwrap_err();
        assert!(err.to_string().contains("EFI/BOOT/BOOTX64.EFI"), "{err}");
    }

    /// Relecture du jalon 1.5 (noyau, M7) : toute fonctionnalité du noyau
    /// est de test et implique `test-build`, qui pose la marque refusée par
    /// `dist` (`bench` et les `selftest-*` n'en avaient pas).
    #[test]
    fn every_kernel_feature_implies_the_test_build_marker() {
        every_feature_implies_test_build(include_str!("../../kernel/Cargo.toml"), 20);
    }

    /// Chaque fonctionnalité du manifeste `manifest` (plus de `min`)
    /// implique `test-build`.
    fn every_feature_implies_test_build(manifest: &str, min: usize) {
        let features = manifest
            .split("[features]")
            .nth(1)
            .expect("section [features]");
        let features = features.split("\n[").next().unwrap_or(features);
        let mut seen = 0;
        for line in features.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (name, deps) = line.split_once('=').expect("fonctionnalité");
            if name.trim() == "test-build" {
                continue;
            }
            seen += 1;
            assert!(
                deps.contains("\"test-build\""),
                "{} sans test-build",
                name.trim()
            );
        }
        assert!(seen > min, "{seen} fonctionnalités lues");
    }

    #[test]
    fn dist_accepts_a_clean_working_tree() {
        assert_eq!(dirty_tree_refusal(&[]), Ok(()));
    }

    #[test]
    fn dist_refuses_a_modified_working_tree_and_names_the_files() {
        let changed = args(&["README.md", "boot/src/main.rs"]);
        let err = dirty_tree_refusal(&changed).unwrap_err();
        assert!(err.contains("arbre de travail modifié"), "{err}");
        assert!(
            err.contains("README.md") && err.contains("boot/src/main.rs"),
            "{err}"
        );
        assert!(err.contains("commit"), "{err}");
    }

    /// Exécute `git` dans `dir` (identité fixée : aucune configuration
    /// globale requise) et exige sa réussite.
    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=basalte",
                "-c",
                "user.email=basalte@localhost",
            ])
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn dist_checks_the_real_working_tree_against_head() {
        let dir = std::env::temp_dir().join(format!("basalte-xtask-dirty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "--quiet"]);
        fs::write(dir.join("README.md"), "propre\n").unwrap();
        fs::write(dir.join(".gitignore"), "/target/\n").unwrap();
        git(&dir, &["add", "README.md", ".gitignore"]);
        git(&dir, &["commit", "--quiet", "-m", "initial"]);

        // Arbre propre : accepté.
        assert_eq!(refuse_dirty_tree(&dir), Ok(()));

        // Fichier non suivi mais ignoré : accepté.
        fs::create_dir_all(dir.join("target")).unwrap();
        fs::write(dir.join("target/artefact"), "construit").unwrap();
        assert_eq!(refuse_dirty_tree(&dir), Ok(()));

        // Fichier suivi modifié : refusé, et nommé.
        fs::write(dir.join("README.md"), "modifié\n").unwrap();
        let err = refuse_dirty_tree(&dir).unwrap_err();
        assert!(err.contains("README.md"), "{err}");

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dist_names_at_most_five_files_then_counts_the_rest() {
        let changed: Vec<String> = (0..8).map(|i| format!("f{i}")).collect();
        let err = dirty_tree_refusal(&changed).unwrap_err();
        assert!(err.contains("f4") && !err.contains("f5"), "{err}");
        assert!(err.contains("8 fichiers"), "{err}");
        assert!(err.contains("et 3 autres"), "{err}");
    }

    #[test]
    fn build_and_run_never_share_a_file_with_a_scenario() {
        let target = Path::new("/t");
        let esp = interactive_esp_dir(target);
        let vars = interactive_vars_file(target);
        assert_eq!(esp, Path::new("/t/run/esp"));
        assert_eq!(vars, Path::new("/t/run/ovmf-vars.fd"));
        for scenario in scenarios(VERSION) {
            let dir = scenario_esp_dir(target, &scenario);
            // Ni le même dossier, ni l'un dans l'autre.
            assert!(
                !dir.starts_with(&esp) && !esp.starts_with(&dir),
                "{}",
                scenario.name
            );
            assert!(!vars.starts_with(&dir), "{}", scenario.name);
            assert_ne!(
                vars,
                scenario_vars_file(target, &scenario),
                "{}",
                scenario.name
            );
        }
        // Le scénario `boot` garde ses propres fichiers.
        let boot = boot_scenario();
        assert_eq!(scenario_esp_dir(target, &boot), Path::new("/t/esp/boot"));
        assert_eq!(
            scenario_vars_file(target, &boot),
            Path::new("/t/ovmf-vars-boot.fd")
        );
    }

    #[test]
    fn no_two_scenarios_share_a_file_so_they_can_run_at_once() {
        // Chaque scénario écrit ses partitions et ses variables UEFI ; QEMU
        // ne partage rien d'autre (sortie série sur son propre tube,
        // fichier temporaire de la partition `fat:rw:` créé unique par
        // QEMU, réseau utilisateur isolé sans port de l'hôte).
        let target = Path::new("/t");
        let mut dirs = Vec::new();
        let mut vars = Vec::new();
        for scenario in scenarios(VERSION) {
            dirs.push((scenario.name, scenario_esp_dir(target, &scenario)));
            vars.push(scenario_vars_file(target, &scenario));
        }
        for (i, (a, dir_a)) in dirs.iter().enumerate() {
            for (b, dir_b) in &dirs[i + 1..] {
                assert!(
                    !dir_a.starts_with(dir_b) && !dir_b.starts_with(dir_a),
                    "{a} et {b}"
                );
            }
        }
        let mut unique = vars.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), vars.len());
    }

    fn args(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_string()).collect()
    }

    /// Les scénarios et un scénario lent fictif, `slow` (Basalte n'en a
    /// plus depuis le départ du chargeur dans Galet ; le mécanisme reste).
    fn suite() -> Vec<Scenario> {
        let mut all = scenarios(VERSION);
        all.push(Scenario {
            name: "slow",
            slow: true,
            timeout: Some(Duration::from_secs(600)),
            ..all[0].clone()
        });
        all
    }

    /// Noms des scénarios que `test <args>` exécuterait.
    fn names(raw: &[&str]) -> Vec<&'static str> {
        match test_request(&args(raw), suite()) {
            Ok(TestRequest::Run { selected, .. }) => selected.iter().map(|s| s.name).collect(),
            other => panic!("{raw:?} : {other:?}"),
        }
    }

    #[test]
    fn test_runs_every_scenario_but_the_slow_ones() {
        let normal = names(&[]);
        assert!(normal.contains(&"boot") && normal.contains(&"panic"));
        assert!(!normal.contains(&"slow"));
        assert_eq!(normal.len(), suite().len() - 1);
    }

    #[test]
    fn test_slow_runs_every_scenario_the_slow_ones_included() {
        let all: Vec<&str> = suite().iter().map(|s| s.name).collect();
        assert_eq!(names(&["--slow"]), all);
    }

    #[test]
    fn test_with_names_runs_exactly_those_in_the_given_order() {
        assert_eq!(names(&["panic", "boot"]), ["panic", "boot"]);
        assert_eq!(names(&["boot", "boot"]), ["boot"]);
    }

    #[test]
    fn a_slow_scenario_runs_when_named() {
        assert_eq!(names(&["slow", "boot"]), ["slow", "boot"]);
    }

    #[test]
    fn an_unknown_name_is_an_error_listing_the_valid_names() {
        let err = test_request(&args(&["boot", "bot"]), scenarios(VERSION)).unwrap_err();
        assert!(err.contains("« bot »"), "{err}");
        for s in scenarios(VERSION) {
            assert!(err.contains(s.name), "{err}");
        }
    }

    #[test]
    fn options_do_not_combine_with_anything_else() {
        for bad in [
            &["--fast"][..],
            &["--slow", "boot"],
            &["boot", "--slow"],
            &["--list", "boot"],
            &["--slow", "--list"],
        ] {
            let err = test_request(&args(bad), scenarios(VERSION)).unwrap_err();
            assert!(err.contains("--slow") && err.contains("--list"), "{err}");
        }
    }

    /// Nombre de tâches que `test <args>` demande.
    fn jobs(raw: &[&str]) -> Option<usize> {
        match test_request(&args(raw), scenarios(VERSION)) {
            Ok(TestRequest::Run { jobs, .. }) => jobs,
            other => panic!("{raw:?} : {other:?}"),
        }
    }

    #[test]
    fn jobs_come_first_and_combine_with_any_selection() {
        assert_eq!(jobs(&[]), None);
        assert_eq!(jobs(&["--jobs", "3"]), Some(3));
        assert_eq!(names(&["--jobs", "3"]), names(&[]));
        assert_eq!(jobs(&["--jobs", "1", "--slow"]), Some(1));
        assert_eq!(names(&["--jobs", "1", "--slow"]).len(), suite().len());
        assert_eq!(jobs(&["--jobs", "2", "boot", "panic"]), Some(2));
        assert_eq!(names(&["--jobs", "2", "boot", "panic"]), ["boot", "panic"]);
    }

    #[test]
    fn jobs_must_be_a_positive_number_given_once_in_front() {
        for bad in [
            &["--jobs"][..],
            &["--jobs", "0"],
            &["--jobs", "x", "boot"],
            &["--jobs", "2", "--jobs", "3"],
            &["boot", "--jobs", "2"],
            &["--jobs", "2", "--list"],
        ] {
            let err = test_request(&args(bad), scenarios(VERSION)).unwrap_err();
            assert!(err.contains("--jobs"), "{bad:?} : {err}");
        }
    }

    #[test]
    fn the_first_line_gives_the_number_of_scenarios_and_of_jobs() {
        assert_eq!(jobs_line(28, 8, 0), "28 scénarios, 8 à la fois au plus");
        assert_eq!(jobs_line(1, 1, 0), "1 scénario, 1 à la fois au plus");
        // Les lents attendent plus qu'ils ne calculent : à côté.
        assert_eq!(
            jobs_line(29, 8, 1),
            "29 scénarios, 8 à la fois au plus, et 1 lent à côté"
        );
        assert_eq!(
            jobs_line(3, 1, 2),
            "3 scénarios, 1 à la fois au plus, et 2 lents à côté"
        );
    }

    #[test]
    fn list_is_a_request_of_its_own() {
        assert!(matches!(
            test_request(&args(&["--list"]), scenarios(VERSION)),
            Ok(TestRequest::List)
        ));
    }

    #[test]
    fn the_list_names_every_scenario_with_its_purpose_and_speed() {
        let all = scenarios(VERSION);
        let lines = list_lines(&all);
        assert_eq!(lines.len(), all.len());
        for (line, s) in lines.iter().zip(&all) {
            assert!(line.starts_with(s.name), "{line}");
            assert!(line.ends_with(s.purpose), "{line}");
            let speed = line[s.name.len()..].split_whitespace().next().unwrap();
            assert_eq!(speed, if s.slow { "lent" } else { "normal" }, "{line}");
        }
        // Colonnes alignées : l'objet commence au même endroit partout.
        let starts: Vec<usize> = lines
            .iter()
            .zip(&all)
            .map(|(line, s)| line.len() - s.purpose.len())
            .collect();
        assert!(starts.windows(2).all(|w| w[0] == w[1]), "{lines:#?}");
    }

    #[test]
    fn each_scenario_line_gives_its_duration() {
        let elapsed = Duration::from_millis(2_340);
        assert_eq!(
            scenario_line("boot", &Ok(Vec::new()), elapsed),
            "scénario boot ... ok (2,4 s)"
        );
        assert_eq!(
            scenario_line("panic", &Err("délai dépassé".to_string()), elapsed),
            "scénario panic ... FAILED (2,4 s) : délai dépassé"
        );
    }

    #[test]
    fn a_measuring_scenario_shows_its_measures_under_its_line() {
        let output = "tsc: 2 GHz\nspec: cost ibpb 101 ns, verw 5 ns, cr3 61 ns, ibrs absent\n\
                      init: started\nbench: null call 93 ns, thread switch 348 ns\n\
                      trace: call entry 10 ns\nipc: round trip 900 ns\nnot bench: x\n";
        let lines = measure_lines(output);
        assert_eq!(
            lines,
            [
                "spec: cost ibpb 101 ns, verw 5 ns, cr3 61 ns, ibrs absent",
                "bench: null call 93 ns, thread switch 348 ns",
                "trace: call entry 10 ns",
                "ipc: round trip 900 ns",
            ]
        );
        assert_eq!(
            scenario_line("bench", &Ok(lines), Duration::from_millis(2_340)),
            "scénario bench ... ok (2,4 s)\n  spec: cost ibpb 101 ns, verw 5 ns, cr3 61 ns, \
             ibrs absent\n  bench: null call 93 ns, thread switch 348 ns\n  trace: call entry \
             10 ns\n  ipc: round trip 900 ns"
        );
    }

    #[test]
    fn test_timeout_defaults_to_sixty_seconds() {
        assert_eq!(parse_timeout(None), Ok(Duration::from_secs(60)));
        assert_eq!(parse_timeout(Some("")), Ok(Duration::from_secs(60)));
    }

    #[test]
    fn test_timeout_takes_a_positive_number_of_seconds() {
        assert_eq!(parse_timeout(Some("1")), Ok(Duration::from_secs(1)));
        assert_eq!(parse_timeout(Some("120")), Ok(Duration::from_secs(120)));
    }

    #[test]
    fn test_timeout_rejects_zero_and_non_numbers() {
        for bad in [
            "0",
            "abc",
            "-5",
            "1.5",
            " 60",
            "60s",
            "99999999999999999999",
        ] {
            let err = parse_timeout(Some(bad)).unwrap_err();
            assert!(
                err.contains("BASALTE_TEST_TIMEOUT") && err.contains(bad),
                "{bad} : {err}"
            );
        }
    }

    /// Exécute `script` (QEMU simulé par `sh`) sous le moniteur du scénario
    /// `name`, comme `run_scenario` ; renvoie la fin, le verdict et la durée.
    fn simulated(name: &str, script: &str) -> (RunEnd, Result<(), String>, Duration) {
        let s = match name {
            // Refus sans code de sortie, comme ceux du chargeur (Galet) :
            // le micrologiciel reprend la main.
            "refusal" => Scenario {
                name: "refusal",
                expects: vec![
                    scenario::Expect::Contains("boot: error: cannot map kernel".to_string()),
                    scenario::Expect::Contains("BdsDxe: failed to start".to_string()),
                ],
                exit_code: None,
                forbids: vec!["init: all checks passed"],
                ..scenarios(VERSION).remove(0)
            },
            _ => scenarios(VERSION)
                .into_iter()
                .find(|s| s.name == name)
                .unwrap(),
        };
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script]);
        let start = std::time::Instant::now();
        let mut monitor = Monitor::new(&s);
        let run = run_with_timeout(cmd, Duration::from_secs(20), &s.input, &mut |line| {
            monitor.line(line)
        })
        .unwrap();
        let verdict = verdict(&s, &run.output, &run.end, &run.sent_at)
            .and_then(|()| check_wall(&s, &run.output, &run.stamps));
        (run.end, verdict, start.elapsed())
    }

    const REFUSED_THEN_RETURNED: &str = "echo 'boot: error: cannot map kernel: writable and \
         executable segment'; echo 'BdsDxe: failed to start Boot0002: Load Error'";

    #[test]
    fn a_refusal_followed_by_a_boot_fails_the_scenario() {
        let (end, verdict, elapsed) = simulated(
            "refusal",
            &format!(
                "{REFUSED_THEN_RETURNED}; sleep 0.5; echo 'init: all checks passed'; exec sleep 60"
            ),
        );
        assert_eq!(end, RunEnd::Stopped);
        let err = verdict.unwrap_err();
        assert!(err.contains("init: all checks passed"), "{err}");
        assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    }

    #[test]
    fn a_refusal_alone_passes_after_the_grace_period() {
        let (end, verdict, elapsed) = simulated(
            "refusal",
            &format!("{REFUSED_THEN_RETURNED}; exec sleep 60"),
        );
        assert_eq!(end, RunEnd::Matched);
        assert_eq!(verdict, Ok(()));
        assert!(elapsed >= scenario::GRACE, "{elapsed:?}");
        assert!(
            elapsed < scenario::GRACE + Duration::from_secs(2),
            "{elapsed:?}"
        );
    }

    #[test]
    fn a_forbidden_text_fails_at_once_even_when_expectations_are_unmet() {
        // Avant : rien ne s'arrêtait avant le délai (« délai dépassé »).
        let (end, verdict, elapsed) =
            simulated("refusal", "echo 'init: all checks passed'; exec sleep 60");
        assert_eq!(end, RunEnd::Stopped);
        assert!(
            verdict
                .unwrap_err()
                .contains("texte interdit présent : « init: all checks passed »")
        );
        assert!(elapsed < Duration::from_secs(2), "{elapsed:?}");
    }

    #[test]
    fn qemu_runs_in_the_workspace_root() {
        let firmware = Firmware {
            code: PathBuf::from("/c.fd"),
            vars: PathBuf::from("/v.fd"),
        };
        let settings = QemuSettings {
            ovmf: ovmf::Ovmf {
                code: PathBuf::from("/c.fd"),
                vars: PathBuf::from("/v.fd"),
            },
            tcg_forced: true,
            timeout: None,
            jobs: None,
        };
        let cmd = qemu_command(
            &settings,
            &firmware,
            Path::new("/esp"),
            true,
            Machine {
                memory_mib: 512,
                ..Machine::PLAIN
            },
            false,
        );
        assert!(cmd.get_args().any(|a| a == "max,la57=off"), "{cmd:?}");
        assert!(cmd.get_args().any(|a| a == "512M"), "{cmd:?}");
        assert_eq!(
            cmd.get_current_dir(),
            Some(check::workspace_root().as_path())
        );
        assert_eq!(cmd.get_program(), "qemu-system-x86_64");
    }

    #[test]
    fn vars_copy_is_fresh_and_writable_even_from_a_read_only_source() {
        let dir = std::env::temp_dir().join(format!("basalte-xtask-vars-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("OVMF_VARS.fd");
        let dst = dir.join("copy.fd");
        fs::write(&src, b"pristine").unwrap();
        let mut read_only = fs::metadata(&src).unwrap().permissions();
        read_only.set_readonly(true);
        fs::set_permissions(&src, read_only).unwrap();

        fresh_vars_copy(&src, &dst).unwrap();
        fs::write(&dst, b"modified by a run").unwrap();
        fresh_vars_copy(&src, &dst).unwrap();

        assert_eq!(fs::read(&dst).unwrap(), b"pristine");
        assert!(!fs::metadata(&dst).unwrap().permissions().readonly());
        fs::remove_dir_all(&dir).unwrap();
    }
}
