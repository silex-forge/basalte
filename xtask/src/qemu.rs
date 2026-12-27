//! Construction de la ligne de commande QEMU.

use std::path::Path;

use basalte_arch::qemu;

/// Variable d'environnement qui, à `1`, impose TCG même si KVM est utilisable.
pub const ENV_NO_KVM: &str = "BASALTE_NO_KVM";

/// Faut-il accélérer par KVM ? Oui s'il est utilisable (`kvm_usable`) et
/// que l'émulation n'est pas imposée (`tcg_forced`, voir [`tcg_forced`]).
pub const fn use_kvm(tcg_forced: bool, kvm_usable: bool) -> bool {
    kvm_usable && !tcg_forced
}

/// Vrai si `no_kvm`, valeur de `BASALTE_NO_KVM`, impose l'émulation (`1`) ;
/// faux si elle est absente, vide ou `0` ; toute autre valeur est une
/// erreur qui la cite (jamais ignorée en silence).
pub fn tcg_forced(no_kvm: Option<&str>) -> Result<bool, String> {
    match no_kvm {
        None | Some("" | "0") => Ok(false),
        Some("1") => Ok(true),
        Some(other) => Err(format!(
            "{ENV_NO_KVM} vaut « {other} » : seules les valeurs 1 (TCG imposé) \
             et 0 ou vide (KVM si disponible) sont admises"
        )),
    }
}

/// Mémoire de la machine virtuelle par défaut, en Mio : celle de `run` et
/// de tous les scénarios sauf `big-memory` (leurs bornes
/// `memory: <n> MiB usable` en dépendent) ; `QemuCommand::memory_mib` en
/// choisit une autre.
pub const MEMORY_MIB: u32 = 256;

/// Commande QEMU ; ne lance rien, produit seulement les arguments.
#[derive(Debug, Clone)]
pub struct QemuCommand {
    ovmf_code: String,
    ovmf_vars_copy: String,
    esp_dir: String,
    headless: bool,
    kvm: bool,
    memory_mib: u32,
    cpu_flags: &'static [&'static str],
    smp: &'static str,
    machine: &'static str,
    devices: &'static [&'static str],
    monitor: bool,
}

impl QemuCommand {
    pub fn new(ovmf_code: &Path, ovmf_vars_copy: &Path, esp_dir: &Path) -> Self {
        Self {
            ovmf_code: ovmf_code.display().to_string(),
            ovmf_vars_copy: ovmf_vars_copy.display().to_string(),
            esp_dir: esp_dir.display().to_string(),
            headless: true,
            kvm: false,
            memory_mib: MEMORY_MIB,
            cpu_flags: &[],
            smp: "",
            machine: "",
            devices: &[],
            monitor: false,
        }
    }

    /// Moniteur de QEMU multiplexé sur le port série (`-serial mon:stdio`) :
    /// `Ctrl-A c` écrit sur l'entrée bascule vers lui et en revient (le
    /// scénario `nmi-user` y envoie `nmi`).
    pub fn monitor(mut self, yes: bool) -> Self {
        self.monitor = yes;
        self
    }

    /// Mémoire de la machine virtuelle, en Mio.
    pub fn memory_mib(mut self, mib: u32) -> Self {
        self.memory_mib = mib;
        self
    }

    /// Propriétés ajoutées au modèle de processeur (`-cpu`), après
    /// `la57=off` : `x2apic=off` pour le scénario `no-x2apic`.
    pub fn cpu_flags(mut self, flags: &'static [&'static str]) -> Self {
        self.cpu_flags = flags;
        self
    }

    /// Processeurs de la machine (`-smp`) : `4`, `4,threads=2`. Vide :
    /// l'option n'est pas donnée, un seul processeur.
    pub fn smp(mut self, smp: &'static str) -> Self {
        self.smp = smp;
        self
    }

    /// Options ajoutées à la machine `q35` (`smbios-entry-point-type=64`).
    /// Vide : aucune.
    pub fn machine(mut self, machine: &'static str) -> Self {
        self.machine = machine;
        self
    }

    /// Périphériques ajoutés (`-device` chacun), après ceux de toute
    /// machine.
    pub fn devices(mut self, devices: &'static [&'static str]) -> Self {
        self.devices = devices;
        self
    }

    pub fn headless(mut self, yes: bool) -> Self {
        self.headless = yes;
        self
    }

    pub fn kvm(mut self, yes: bool) -> Self {
        self.kvm = yes;
        self
    }

    /// Arguments à passer à `qemu-system-x86_64`. La pagination à 5 niveaux
    /// (`la57`) n'est jamais offerte : un micrologiciel qui l'activerait
    /// ferait refuser le démarrage par le chargeur (`unsupported paging
    /// mode`), et `-cpu max` (TCG) l'offre par défaut.
    ///
    /// Réseau : la carte de QEMU par défaut apporte sa ROM de démarrage
    /// réseau, qu'OVMF essaie (PXE) après chaque option refusée. La carte
    /// est donc déclarée sans ROM (`romfile=` vide ; OVMF n'a pas de pilote
    /// propre pour l'`e1000e`), reliée à un réseau utilisateur isolé
    /// (`restrict=on` : aucun accès à l'extérieur). Pas de `-nic none` :
    /// mesuré avec QEMU 11.1 et KVM, sans moteur réseau la machine gèle au
    /// démarrage du micrologiciel dans un lancement sur quatre environ
    /// (débloquée par la seule connexion au moniteur : la boucle principale
    /// de QEMU attend), alors qu'avec ce réseau aucun gel en vingt essais.
    pub fn args(&self) -> Vec<String> {
        let machine = if self.machine.is_empty() {
            "q35".to_string()
        } else {
            format!("q35,{}", self.machine)
        };
        // 00:02.0, que la carte réseau prend d'ordinaire, est la place d'une
        // carte graphique intégrée : rendue à qui la demande.
        let network = if self.devices.iter().any(|d| d.contains("addr=02.0")) {
            "e1000e,netdev=net0,romfile=,addr=05.0"
        } else {
            "e1000e,netdev=net0,romfile="
        };
        let mut args = vec!["-machine".to_string(), machine];
        let model = if self.kvm { "host" } else { "max" };
        let mut cpu = format!("{model},la57=off");
        // TSC invariant (0.39.0) : `host` le cache, faute de quoi le noyau
        // s'en tient au battement. L'émulation ne sait pas l'offrir.
        if self.kvm {
            cpu.push_str(",+invtsc");
        }
        for flag in self.cpu_flags {
            cpu.push(',');
            cpu.push_str(flag);
        }
        args.extend(["-cpu".to_string(), cpu]);
        if self.kvm {
            args.extend(["-accel", "kvm"].map(String::from));
        }
        args.extend([
            "-m".to_string(),
            format!("{}M", self.memory_mib),
            "-drive".to_string(),
            format!("if=pflash,format=raw,readonly=on,file={}", self.ovmf_code),
            "-drive".to_string(),
            format!("if=pflash,format=raw,file={}", self.ovmf_vars_copy),
            "-drive".to_string(),
            format!("format=raw,file=fat:rw:{}", self.esp_dir),
            "-serial".to_string(),
            if self.monitor { "mon:stdio" } else { "stdio" }.to_string(),
            "-device".to_string(),
            format!("isa-debug-exit,iobase={:#x},iosize=0x04", qemu::EXIT_PORT),
            "-no-reboot".to_string(),
            "-netdev".to_string(),
            "user,id=net0,restrict=on".to_string(),
            "-device".to_string(),
            network.to_string(),
        ]);
        if !self.smp.is_empty() {
            args.extend(["-smp", self.smp].map(String::from));
        }
        for device in self.devices {
            // La mémoire d'un périphérique (`ivshmem-plain,memdev=…`) est un
            // objet de QEMU, déclaré dans la même liste avant lui.
            let option = if device.starts_with("memory-backend-") {
                "-object"
            } else {
                "-device"
            };
            args.extend([option, device].map(String::from));
        }
        if self.headless {
            args.extend(["-display", "none"].map(String::from));
        }
        args
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd() -> QemuCommand {
        QemuCommand::new(Path::new("c"), Path::new("v"), Path::new("esp"))
    }

    #[test]
    fn the_memory_is_256_mib_unless_asked_otherwise() {
        let memory = |c: QemuCommand| {
            let args = c.args();
            let at = args.iter().position(|a| a == "-m").unwrap();
            args[at + 1].clone()
        };
        assert_eq!(memory(cmd()), "256M");
        assert_eq!(memory(cmd().memory_mib(8192)), "8192M");
    }

    #[test]
    fn cpu_flags_follow_la57_off_with_and_without_kvm() {
        let cpu = |c: QemuCommand| {
            let args = c.args();
            let at = args.iter().position(|a| a == "-cpu").unwrap();
            args[at + 1].clone()
        };
        assert_eq!(cpu(cmd()), "max,la57=off");
        assert_eq!(
            cpu(cmd().cpu_flags(&["x2apic=off"])),
            "max,la57=off,x2apic=off"
        );
        assert_eq!(
            cpu(cmd().kvm(true).cpu_flags(&["x2apic=off"])),
            "host,la57=off,+invtsc,x2apic=off"
        );
    }

    #[test]
    fn qemu_args_are_headless_q35_with_exit_device() {
        let a = cmd().args().join(" ");
        for needle in [
            "-machine q35",
            "-cpu max,la57=off",
            "-m 256M",
            "-display none",
            "-serial stdio",
            "-no-reboot",
            "isa-debug-exit,iobase=0xf4,iosize=0x04",
            "file=fat:rw:esp",
            "readonly=on,file=c",
            "if=pflash,format=raw,file=v",
            "-netdev user,id=net0,restrict=on -device e1000e,netdev=net0,romfile=",
        ] {
            assert!(a.contains(needle), "{needle} absent de {a}");
        }
        assert!(!a.contains("kvm"));
        // Pas de « -nic none » : sans moteur réseau, QEMU (11.1, KVM) gèle
        // parfois au démarrage du micrologiciel (voir `args`). Une seule
        // carte : la carte par défaut n'est pas ajoutée en plus.
        assert!(!a.contains("-nic"), "{a}");
    }

    #[test]
    fn processors_are_announced_only_when_asked() {
        assert!(!cmd().args().contains(&"-smp".to_string()));
        let a = cmd().devices(&["virtio-rng-pci,disable-legacy=on"]).args();
        let at = a.iter().rposition(|x| x == "-device").unwrap();
        assert_eq!(a[at + 1], "virtio-rng-pci,disable-legacy=on");
        assert_eq!(
            cmd().args().iter().filter(|x| *x == "-device").count() + 1,
            a.iter().filter(|x| *x == "-device").count()
        );
        // La mémoire d'un périphérique est un objet, déclaré avant lui.
        let a = cmd()
            .devices(&["memory-backend-ram,id=w,size=1M", "ivshmem-plain,memdev=w"])
            .args()
            .join(" ");
        assert!(
            a.contains("-object memory-backend-ram,id=w,size=1M -device ivshmem-plain,memdev=w"),
            "{a}"
        );
        // La carte réseau laisse 00:02.0 à qui le demande.
        let a = cmd().devices(&["edu,addr=02.0"]).args().join(" ");
        assert!(a.contains("e1000e,netdev=net0,romfile=,addr=05.0 "), "{a}");
        let a = cmd().machine("smbios-entry-point-type=64").args().join(" ");
        assert!(
            a.starts_with("-machine q35,smbios-entry-point-type=64 "),
            "{a}"
        );
        assert!(cmd().args().join(" ").starts_with("-machine q35 "));
        let a = cmd().smp("4,threads=2").args().join(" ");
        assert!(a.contains("-smp 4,threads=2"), "{a}");
    }

    #[test]
    fn qemu_window_mode_drops_display_none() {
        assert!(
            !cmd()
                .headless(false)
                .args()
                .contains(&"-display".to_string())
        );
    }

    #[test]
    fn qemu_kvm_adds_accel_and_host_cpu() {
        let a = cmd().kvm(true).args().join(" ");
        assert!(a.contains("-cpu host,la57=off,+invtsc ") && a.contains("-accel kvm"));
        assert!(!a.contains("-cpu max"));
    }

    #[test]
    fn five_level_paging_is_never_offered() {
        for kvm in [false, true] {
            let args = cmd().kvm(kvm).args();
            let cpu = args.iter().position(|a| a == "-cpu").unwrap();
            assert!(args[cpu + 1].contains(",la57=off"), "{args:?}");
            assert!(!args[cpu + 1].contains("la57=on"), "{args:?}");
        }
    }

    #[test]
    fn basalte_no_kvm_forces_tcg() {
        assert_eq!(tcg_forced(None), Ok(false));
        assert_eq!(tcg_forced(Some("0")), Ok(false));
        assert_eq!(tcg_forced(Some("")), Ok(false));
        assert_eq!(tcg_forced(Some("1")), Ok(true));
        assert!(use_kvm(false, true));
        assert!(!use_kvm(false, false));
        assert!(!use_kvm(true, true));
        assert!(!use_kvm(true, false));
    }

    #[test]
    fn basalte_no_kvm_rejects_other_values() {
        for value in ["yes", "2", " 1"] {
            let err = tcg_forced(Some(value)).unwrap_err();
            assert!(
                err.contains("BASALTE_NO_KVM") && err.contains(value),
                "{err}"
            );
        }
    }
}
