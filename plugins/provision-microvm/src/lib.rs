//! Sandboxes and hosts as Cloud Hypervisor micro VMs (docs/dev/plans/vms.md):
//! both provisioner contracts (docs/plugins.md) on `vendetta-vm`. Each VM is
//! a user unit, `vendetta-microvm@NAME.service`, whose `boot` runs passt
//! (`--vhost-user`, rootless networking) and the VMM in its cgroup; the
//! guest agent is reached over hybrid vsock, a 0600 socket in the VM's
//! runtime folder. Images are the container runtime's (`[vms] images`).

pub mod cli;
pub mod host;
pub mod machine;
pub mod systemd;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, bail, ensure};
use cli::Exec;
use machine::{Disk, Kind, Machine};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use systemd::Systemd;
use vendetta_provision::vm_settings::{VmSettings, bytes, program};
use vendetta_provision::{
    Call, Container, ImageInfo, Provisioner, Request, Spec, Stats, Status, VmSupport, Volume,
    bounded, ended::Ended, host::HostCall, oci::Runtime,
};
pub use vendetta_vm::backend::{GUEST_TARGET, HOST_TARGET, IMAGE_USER as IMAGE_USER_NAME};
use vendetta_vm::{
    backend::{self, Backend, Holding, ONCE_MEMORY},
    budget::Budget,
    disk,
    image::{self, Base, Images},
    layout::Layout,
    seed::{self, Seed, SeedVolume},
    support, volume,
};

/// The image's user inside a sandbox: the sandbox image's `agent`, as
/// rootless Podman maps it.
pub const IMAGE_USER: (u32, u32) = (1000, 1000);
/// How long a guest powering off has before its VMM is stopped.
const POWEROFF: Duration = Duration::from_secs(20);
/// One probe of the guest agent.
const PROBE: Duration = Duration::from_secs(3);

/// The programs a micro VM needs, and where its files go.
#[derive(Clone, Debug)]
pub struct Tools {
    pub hypervisor: PathBuf,
    pub ch_remote: PathBuf,
    pub passt: PathBuf,
    pub systemctl: PathBuf,
    /// This program: what units and `exec_command` argv run.
    pub this: PathBuf,
    /// The units' folder, when known; else asked of the user manager.
    pub units: Option<PathBuf>,
    /// Each VM's runtime folder is `runtime/NAME`.
    pub runtime: PathBuf,
    /// The cgroup filesystem's root.
    pub cgroup: PathBuf,
}

impl Tools {
    /// The programs `[vms]` names, else those on `PATH`.
    pub fn find(settings: &VmSettings) -> Self {
        let first = |names: &[&str]| program(None, names);
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            // SAFETY: getuid has no failure mode.
            .unwrap_or_else(|| PathBuf::from(format!("/run/user/{}", unsafe { libc::getuid() })));
        Self {
            hypervisor: program(
                settings.cloud_hypervisor.as_deref(),
                &["cloud-hypervisor-static", "cloud-hypervisor"],
            ),
            ch_remote: program(
                settings.ch_remote.as_deref(),
                &["ch-remote-static", "ch-remote"],
            ),
            passt: program(settings.passt.as_deref(), &["passt"]),
            systemctl: first(&["systemctl"]),
            this: std::env::current_exe()
                .unwrap_or_else(|_| PathBuf::from("vendetta-provision-microvm")),
            units: None,
            runtime: runtime.join("vendetta-microvm"),
            cgroup: PathBuf::from("/sys/fs/cgroup"),
        }
    }

    pub fn systemd(&self) -> Systemd<'_> {
        Systemd {
            program: &self.systemctl,
        }
    }

    fn unit_dir(&self) -> Result<PathBuf> {
        match &self.units {
            Some(units) => Ok(units.clone()),
            None => {
                let home = std::env::var_os("HOME").context("No HOME")?;
                self.systemd().unit_dir(Path::new(&home))
            }
        }
    }

    /// Whether micro VMs run here, and the first thing missing when not.
    pub fn support(&self) -> VmSupport {
        let names: Vec<String> = [
            &self.hypervisor,
            &self.ch_remote,
            &self.passt,
            &self.systemctl,
        ]
        .iter()
        .map(|path| path.display().to_string())
        .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        support::probe(&names)
    }
}

/// The provisioner; `tools` are each call's `[vms]` and `PATH`'s unless set.
#[derive(Default)]
pub struct CloudHypervisor {
    pub tools: Option<Tools>,
}

impl CloudHypervisor {
    fn with<T>(
        &self,
        settings: Option<&Value>,
        deadline: Duration,
        then: impl FnOnce(&Vms) -> Result<T>,
    ) -> Result<T> {
        let settings = VmSettings::from_call(settings)?;
        let found;
        let tools = match &self.tools {
            Some(tools) => tools,
            None => {
                found = Tools::find(&settings);
                &found
            }
        };
        then(&Vms::new(tools, settings, deadline)?)
    }
}

impl Provisioner for CloudHypervisor {
    fn call(&self, call: Call) -> Result<Value> {
        self.with(call.settings.as_ref(), call.deadline(), |vms| {
            vms.call(call.request)
        })
    }

    fn host(&self, call: HostCall) -> Result<Value> {
        self.with(call.settings.as_ref(), call.deadline(), |vms| {
            vms.host(call.request)
        })
    }
}

/// One call's view: `[vms]`, its folder, its budget, and the deadline.
pub struct Vms<'a> {
    pub tools: &'a Tools,
    pub settings: VmSettings,
    pub dir: PathBuf,
    pub layout: Layout,
    pub budget: Budget,
    pub end: Instant,
}

impl<'a> Vms<'a> {
    pub fn new(tools: &'a Tools, settings: VmSettings, deadline: Duration) -> Result<Self> {
        let dir = settings.dir()?;
        Ok(Self {
            tools,
            budget: Budget::from_settings(&settings)?,
            layout: Layout::new(&dir),
            dir,
            settings,
            end: Instant::now() + deadline,
        })
    }

    fn left(&self) -> Duration {
        self.end.saturating_duration_since(Instant::now())
    }

    /// The container runtime that holds the images.
    pub fn images(&self) -> Result<Runtime> {
        backend::images(&self.settings.images)
    }

    fn call(&self, request: Request) -> Result<Value> {
        backend::call(self, request)
    }

    /// `exec`'s command line for `name`, as its default user unless named.
    pub fn exec(
        &self,
        name: &str,
        user: Option<String>,
        workdir: Option<&Path>,
        terminal: Option<Vec<(String, String)>>,
        command: Vec<String>,
    ) -> Result<Exec> {
        let machine = Machine::read(&self.layout, machine::valid_name(name)?)?;
        let command = if command.is_empty() {
            vec!["/bin/bash".into(), "-l".into()]
        } else {
            command
        };
        Ok(Exec {
            dir: self.dir.clone(),
            name: name.to_owned(),
            user: Some(user.unwrap_or(machine.user)),
            workdir: workdir.map(|workdir| workdir.display().to_string()),
            tty: terminal.is_some(),
            env: terminal.unwrap_or_default(),
            command,
        })
    }

    /// Runs `exec`, its output read. A VM that did not run it to its end is
    /// an error.
    fn run_exec(&self, exec: &Exec, deadline: Duration) -> Result<vendetta_provision::Ran> {
        let ended = Ended::new();
        let argv = Exec {
            command: ended.wrap(&exec.command),
            ..exec.clone()
        }
        .argv(&self.tools.this);
        let mut command = Command::new(&argv[0]);
        command.args(&argv[1..]);
        ended.read(bounded(command, deadline)?)
    }

    /// The base of `reference`'s image, made when missing.
    fn base(&self, reference: &str) -> Result<Base> {
        let images = self.images()?;
        let found: Option<ImageInfo> = serde_json::from_value(images.call(
            Request::Image {
                reference: reference.to_owned(),
            },
            self.left(),
        )?)?;
        let id = found.with_context(|| format!("No image {reference}"))?.id;
        let base = image::base_for(
            &self.layout,
            &self.budget,
            &Images {
                program: images.program.clone(),
            },
            &id,
        )?;
        Ok(base)
    }

    fn supported(&self) -> Result<()> {
        let support = self.tools.support();
        ensure!(
            support.available,
            "Micro VMs don't run here: {}",
            support.reason.unwrap_or_default()
        );
        Ok(())
    }

    fn create_sandbox(&self, spec: Spec) -> Result<()> {
        ensure!(
            spec.binds.is_empty(),
            "A micro VM mounts nothing of this host's: its binds must be empty"
        );
        let memory = match spec.memory.trim() {
            "" => bytes(&self.settings.memory)?,
            memory => bytes(memory)?,
        };
        let cpus = spec
            .cpus
            .map(|cpus| cpus.ceil() as u32)
            .unwrap_or(self.settings.cpus);
        self.make(Made {
            name: &spec.name,
            kind: Kind::Sandbox,
            image: &spec.image,
            memory,
            cpus,
            volumes: &spec.volumes,
            env: spec.env.clone(),
            workdir: Some(spec.workdir.display().to_string()),
            pids: spec.pids,
            labels: &spec.labels,
            network: true,
        })
    }

    /// Makes a sandbox's or a throwaway run's disks, seed, and record, and
    /// starts it; nothing of it is left when that fails.
    fn make(&self, made: Made) -> Result<()> {
        let name = machine::valid_name(made.name)?.to_owned();
        ensure!(
            !Machine::exists(&self.layout, &name),
            "The micro VM {name} exists"
        );
        self.supported()?;
        let written = (|| {
            let base = self.base(made.image)?;
            let disk_size = bytes(&self.settings.disk)?;
            let os = disk::os_disk(&self.layout, &self.budget, &name, &base, disk_size)?;
            let mut disks = Vec::new();
            let mut volumes = Vec::new();
            for mount in made.volumes {
                let path = self.layout.volume(&mount.volume);
                ensure!(path.is_file(), "No volume {}", mount.volume);
                let serial = volume::serial(&mount.volume);
                volumes.push(SeedVolume {
                    serial: serial.clone(),
                    path: mount.path.clone(),
                });
                disks.push(Disk {
                    path,
                    serial,
                    readonly: false,
                });
            }
            let seed = Seed {
                name: name.clone(),
                hostname: name.clone(),
                token: seed::token()?,
                env: made.env,
                workdir: made.workdir,
                pids: made.pids,
                volumes,
                config: None,
                enroll: None,
            };
            let seed_path = self.layout.disks(&name).join("seed.img");
            seed::write(&seed_path, &seed)?;
            disks.insert(
                0,
                Disk {
                    path: seed_path,
                    serial: seed::SERIAL.into(),
                    readonly: true,
                },
            );
            disk::write_labels(&self.layout, &name, made.labels)?;
            Machine {
                kind: made.kind,
                cpus: self.cpus(made.cpus),
                memory: made.memory,
                disk: disk_size,
                image: base.meta.image_id.clone(),
                user: IMAGE_USER_NAME.into(),
                kernel: base.kernel,
                initrd: base.initrd,
                rootfs: base.rootfs,
                os,
                disks,
                runtime: self.tools.runtime.join(&name),
                seed,
                enrolled: false,
                hypervisor: None,
                passt: None,
                network: made.network,
                host_loopback: Some(false),
            }
            .write(&self.layout, &name)
        })();
        if let Err(error) = written {
            let _ = disk::remove(&self.layout, &name);
            return Err(error);
        }
        self.start(&name).inspect_err(|_| {
            let _ = self.destroy(&name);
        })
    }

    /// Every VM in the folder, of any kind, by name.
    fn machines(&self) -> Result<Vec<(String, Machine)>> {
        let mut machines = Vec::new();
        for kind in [Kind::Sandbox, Kind::Host, Kind::Once] {
            machines.extend(Machine::all(&self.layout, kind)?);
        }
        Ok(machines)
    }

    /// At least one, at most this host's.
    fn cpus(&self, cpus: u32) -> u32 {
        let most = std::thread::available_parallelism()
            .map(|cpus| cpus.get() as u32)
            .unwrap_or(1);
        cpus.clamp(1, most)
    }

    fn containers(&self, names: &[String]) -> Result<BTreeMap<String, Container>> {
        let mut machines = BTreeMap::new();
        for name in names {
            if machine::valid_name(name).is_err() {
                continue;
            }
            if let Some(machine) = Machine::find(&self.layout, name)?
                && machine.kind == Kind::Sandbox
            {
                machines.insert(name.clone(), machine);
            }
        }
        let units = self
            .tools
            .systemd()
            .units(&machines.keys().cloned().collect::<Vec<_>>())?;
        let mut found = BTreeMap::new();
        for (name, machine) in machines {
            found.insert(
                name.clone(),
                Container {
                    status: units
                        .get(&name)
                        .map(|unit| unit.status)
                        .unwrap_or(Status::Stopped),
                    image: machine.image,
                    labels: disk::labels(&self.layout, &name)?,
                    lost: false,
                },
            );
        }
        Ok(found)
    }

    fn stats(&self, running: &[String], sized: &[String]) -> Result<BTreeMap<String, Stats>> {
        let mut found: BTreeMap<String, Stats> = BTreeMap::new();
        let mut machines = BTreeMap::new();
        for name in running {
            if machine::valid_name(name).is_ok()
                && let Some(machine) = Machine::find(&self.layout, name)?
            {
                machines.insert(name.clone(), machine);
            }
        }
        let units = self
            .tools
            .systemd()
            .units(&machines.keys().cloned().collect::<Vec<_>>())?;
        let cgroups: Vec<(String, PathBuf)> = units
            .iter()
            .filter(|(_, unit)| unit.status == Status::Running)
            .filter_map(|(name, unit)| {
                let cgroup = unit.cgroup.as_ref()?.trim_start_matches('/');
                Some((name.clone(), self.tools.cgroup.join(cgroup)))
            })
            .collect();
        let cpu = cpu_usage(&cgroups, Duration::from_millis(250));
        for (name, path) in &cgroups {
            found.insert(
                name.clone(),
                Stats {
                    cpu: cpu.get(name).copied(),
                    memory: std::fs::read_to_string(path.join("memory.current"))
                        .ok()
                        .and_then(|text| text.trim().parse().ok())
                        .or_else(|| units.get(name).and_then(|unit| unit.memory)),
                    memory_limit: machines.get(name).map(|machine| machine.memory),
                    disk: None,
                },
            );
        }
        for name in sized {
            if machine::valid_name(name).is_ok()
                && Machine::exists(&self.layout, name)
                && let Ok(allocated) = disk::allocated(&self.layout, name)
            {
                found.entry(name.clone()).or_default().disk = Some(allocated);
            }
        }
        Ok(found)
    }

    /// Writes the unit, starts it, and waits for the guest agent.
    pub fn start(&self, name: &str) -> Result<()> {
        self.start_with(name, None)
    }

    pub(crate) fn start_with(&self, name: &str, host_loopback: Option<bool>) -> Result<()> {
        let name = machine::valid_name(name)?;
        let mut machine = Machine::read(&self.layout, name)?;
        let host_loopback = host_loopback.filter(|_| machine.kind == Kind::Host);
        // `boot` runs what this call's `[vms]` names, and the host's current
        // coordinator-loopback flag.
        let programs = (
            Some(self.tools.hypervisor.clone()),
            Some(self.tools.passt.clone()),
        );
        if (machine.hypervisor.clone(), machine.passt.clone()) != programs
            || host_loopback.is_some_and(|flag| machine.host_loopback != Some(flag))
        {
            (machine.hypervisor, machine.passt) = programs;
            if let Some(flag) = host_loopback {
                machine.host_loopback = Some(flag);
            }
            machine.write(&self.layout, name)?;
        }
        {
            let lock = self.budget.lock(&self.layout)?;
            self.budget.check(&lock, &self.layout, 0)?;
        }
        let systemd = self.tools.systemd();
        systemd.install(
            &self.tools.unit_dir()?,
            name,
            &machine::unit_text(
                &self.tools.this,
                &self.dir,
                name,
                machine::test_slice().as_deref(),
            ),
        )?;
        systemd.enable_now(name)?;
        self.wait_agent(name, &machine)
    }

    /// Until the guest agent runs `true`, within the call's deadline.
    fn wait_agent(&self, name: &str, machine: &Machine) -> Result<()> {
        let exec = Exec {
            dir: self.dir.clone(),
            name: name.to_owned(),
            user: Some("root".into()),
            workdir: None,
            env: Vec::new(),
            tty: false,
            command: vec!["true".into()],
        };
        let systemd = self.tools.systemd();
        loop {
            if machine.vsock().exists()
                && self
                    .run_exec(&exec, PROBE.min(self.left()))
                    .is_ok_and(|ran| ran.success())
            {
                return Ok(());
            }
            if systemd.status(name)? == Status::Stopped {
                bail!(
                    "The micro VM {name} stopped while booting: journalctl --user -u {}",
                    machine::unit(name)
                );
            }
            if self.left().is_zero() {
                bail!(
                    "The micro VM {name} started, but its guest agent did not answer in time: journalctl --user -u {}",
                    machine::unit(name)
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Powers the guest off through its agent, then stops the unit.
    pub fn stop(&self, name: &str) -> Result<()> {
        let name = machine::valid_name(name)?;
        let machine = Machine::read(&self.layout, name)?;
        let systemd = self.tools.systemd();
        if systemd.status(name)? == Status::Running {
            let poweroff = Exec {
                dir: self.dir.clone(),
                name: name.to_owned(),
                user: Some("root".into()),
                workdir: None,
                env: Vec::new(),
                tty: false,
                command: vec!["systemctl".into(), "poweroff".into()],
            };
            if !self
                .run_exec(&poweroff, PROBE)
                .is_ok_and(|ran| ran.success())
            {
                // No agent: ACPI's power button, which a guest may heed.
                let mut button = Command::new(&self.tools.ch_remote);
                button
                    .arg("--api-socket")
                    .arg(machine.api_socket())
                    .arg("power-button");
                let _ = bounded(button, PROBE);
            }
            let end = Instant::now() + POWEROFF.min(self.left());
            while Instant::now() < end && systemd.status(name)? != Status::Stopped {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        systemd.disable_now(name)?;
        machine::remove_runtime(&machine)
    }

    fn remove(&self, name: &str, force: bool) -> Result<()> {
        let name = machine::valid_name(name)?;
        if !Machine::exists(&self.layout, name) {
            bail!("No such micro VM: {name}");
        }
        if !force && self.tools.systemd().status(name)? != Status::Stopped {
            bail!("The micro VM {name} is running: stop it first");
        }
        self.destroy(name)
    }

    /// Stops `name` at once and deletes its unit, sockets, and disks.
    pub fn destroy(&self, name: &str) -> Result<()> {
        let name = machine::valid_name(name)?;
        self.tools
            .systemd()
            .uninstall(&self.tools.unit_dir()?, name)?;
        if let Some(machine) = Machine::find(&self.layout, name)? {
            machine::remove_runtime(&machine)?;
        }
        disk::remove(&self.layout, name)
    }
}

impl Backend for Vms<'_> {
    const WHAT: &'static str = "a micro VM";
    const STAYS: &'static str = "micro VM sandboxes run on this host only";

    fn left(&self) -> Duration {
        Vms::left(self)
    }
    fn layout(&self) -> &Layout {
        &self.layout
    }
    fn budget(&self) -> &Budget {
        &self.budget
    }
    fn images(&self) -> Result<Runtime> {
        Vms::images(self)
    }
    // Enabled units start with the user's manager: nothing to set up.
    fn setup(&self, _person: bool) -> Result<()> {
        Ok(())
    }
    fn image_user(&self) -> Result<(u32, u32)> {
        Ok(IMAGE_USER)
    }
    fn support(&self) -> VmSupport {
        self.tools.support()
    }
    fn containers(&self, names: &[String]) -> Result<BTreeMap<String, Container>> {
        Vms::containers(self, names)
    }
    fn stats(&self, running: &[String], sized: &[String]) -> Result<BTreeMap<String, Stats>> {
        Vms::stats(self, running, sized)
    }
    fn prepare(&self, image: &str) -> Result<()> {
        self.base(image).map(drop)
    }
    fn create(&self, spec: Spec) -> Result<()> {
        self.create_sandbox(spec)
    }
    fn start(&self, name: &str) -> Result<()> {
        Vms::start(self, name)
    }
    fn stop(&self, name: &str) -> Result<()> {
        Vms::stop(self, name)
    }
    fn remove(&self, name: &str, force: bool) -> Result<()> {
        Vms::remove(self, name, force)
    }
    fn using_volume(&self, name: &str) -> Result<Option<String>> {
        let serial = volume::serial(name);
        Ok(self
            .machines()?
            .into_iter()
            .find(|(_, machine)| machine.disks.iter().any(|disk| disk.serial == serial))
            .map(|(vm, _)| vm))
    }
    fn using_image(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .machines()?
            .into_iter()
            .find(|(_, machine)| machine.image == id)
            .map(|(vm, _)| vm))
    }
    fn holdings(&self) -> Result<Vec<Holding>> {
        let mut machines = Vec::new();
        for kind in [Kind::Sandbox, Kind::Once] {
            machines.extend(Machine::all(&self.layout, kind)?);
        }
        let names: Vec<String> = machines.iter().map(|(name, _)| name.clone()).collect();
        let units = self.tools.systemd().units(&names)?;
        Ok(machines
            .into_iter()
            .filter(|(name, _)| {
                units
                    .get(name)
                    .is_some_and(|unit| unit.status != Status::Stopped)
            })
            .map(|(name, machine)| Holding {
                serials: machine.disks.into_iter().map(|disk| disk.serial).collect(),
                mounts: machine.seed.volumes,
                name,
            })
            .collect())
    }
    fn exec(
        &self,
        name: &str,
        user: Option<String>,
        workdir: Option<&Path>,
        command: Vec<String>,
    ) -> Result<vendetta_provision::Ran> {
        let exec = Vms::exec(self, name, user, workdir, None, command)?;
        self.run_exec(&exec, Vms::left(self))
    }
    fn exec_command(
        &self,
        name: &str,
        user: Option<String>,
        workdir: Option<&Path>,
        terminal: Option<vendetta_provision::Terminal>,
        command: Vec<String>,
    ) -> Result<Vec<String>> {
        let exec = Vms::exec(
            self,
            name,
            user,
            workdir,
            terminal.map(|terminal| terminal.env),
            command,
        )?;
        Ok(exec.argv(&self.tools.this))
    }
    fn make_once(&self, name: &str, image: &str, volumes: &[Volume], network: bool) -> Result<()> {
        self.make(Made {
            name,
            kind: Kind::Once,
            image,
            memory: ONCE_MEMORY,
            cpus: 1,
            volumes,
            env: Vec::new(),
            workdir: None,
            pids: None,
            labels: &[],
            network,
        })
    }
    fn run_as(
        &self,
        name: &str,
        user: &str,
        command: Vec<String>,
    ) -> Result<vendetta_provision::Ran> {
        let exec = Exec {
            dir: self.dir.clone(),
            name: name.to_owned(),
            user: Some(user.to_owned()),
            workdir: None,
            env: Vec::new(),
            tty: false,
            command,
        };
        self.run_exec(&exec, Vms::left(self))
    }
    fn destroy_once(&self, name: &str) -> Result<()> {
        self.destroy(name)
    }
}

/// What `make` makes.
struct Made<'a> {
    name: &'a str,
    kind: Kind,
    image: &'a str,
    memory: u64,
    cpus: u32,
    volumes: &'a [Volume],
    env: Vec<(String, String)>,
    workdir: Option<String>,
    pids: Option<u32>,
    labels: &'a [(String, String)],
    network: bool,
}

/// Cores busy in each cgroup over `window`, from `cpu.stat`'s `usage_usec`.
fn cpu_usage(cgroups: &[(String, PathBuf)], window: Duration) -> BTreeMap<String, f64> {
    let usage = |path: &Path| -> Option<u64> {
        std::fs::read_to_string(path.join("cpu.stat"))
            .ok()?
            .lines()
            .find_map(|line| line.strip_prefix("usage_usec ")?.trim().parse().ok())
    };
    if cgroups.is_empty() {
        return BTreeMap::new();
    }
    let before: Vec<Option<u64>> = cgroups.iter().map(|(_, path)| usage(path)).collect();
    let started = Instant::now();
    std::thread::sleep(window);
    let elapsed = started.elapsed().as_micros() as f64;
    cgroups
        .iter()
        .zip(before)
        .filter_map(|((name, path), before)| {
            let after = usage(path)?;
            Some((name.clone(), after.saturating_sub(before?) as f64 / elapsed))
        })
        .collect()
}
