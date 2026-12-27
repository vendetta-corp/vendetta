//! Sandboxes and hosts as a full VM under libvirt's session (QEMU/KVM): both
//! provisioner contracts (docs/plugins.md), on `vendetta-vm`
//! (docs/dev/plans/vms.md). Images stay the container runtime's
//! (`[vms] images`); each VM is a domain with its folder's disks, reached
//! through its guest agent over kernel vsock (`exec`).

pub mod domain;
pub mod exec;
pub mod net;
pub mod record;
pub mod setup;
pub mod virsh;

use anyhow::{Context, Result, bail, ensure};
use domain::{Disk, Domain, Role};
use record::Record;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use vendetta_provision::vm_settings::{VmSettings, bytes};
use vendetta_provision::{
    Argv, Call, Container, ImageInfo, Provisioner, Ran, Request, Spec, Stats, Status, Terminal,
    Volume, bounded,
    ended::Ended,
    host::{HostCall, HostInfo, HostRequest, HostSpec, NOT_SUPPORTED},
    oci::{Runtime, image_uid},
};
pub use vendetta_vm::backend::IMAGE_USER;
use vendetta_vm::{
    backend::{self, Backend, HOST_TARGET, Holding, ONCE_MEMORY},
    budget::Budget,
    disk,
    image::{self, Base, Images},
    layout::Layout,
    seed::{self, Seed, SeedVolume},
    support, volume,
};
use virsh::Virsh;

pub struct Libvirt;

/// A host's home disk's serial and file.
pub const HOME_SERIAL: &str = "home";
pub const HOME_FILE: &str = "home.img";
/// What a host's guest touches once its worker has joined.
pub const ENROLLED_MARK: &str = "/var/lib/vendetta/enrolled";
/// How long `stop` waits for the guest to power off before turning it off.
const SHUTDOWN: Duration = Duration::from_secs(20);

impl Provisioner for Libvirt {
    fn call(&self, call: Call) -> Result<Value> {
        let vms = Vms::new(call.settings.as_ref(), call.deadline())?;
        vms.call(call.request)
    }

    fn host(&self, call: HostCall) -> Result<Value> {
        let vms = Vms::new(call.settings.as_ref(), call.deadline())?;
        vms.host(call.request)
    }
}

/// One call's view of `[vms]`: the folder, its budget, libvirt, and the
/// call's end.
pub struct Vms {
    pub settings: VmSettings,
    pub layout: Layout,
    pub budget: Budget,
    pub end: Instant,
}

fn null() -> Value {
    Value::Null
}

impl Vms {
    pub fn new(settings: Option<&Value>, deadline: Duration) -> Result<Self> {
        let settings = VmSettings::from_call(settings)?;
        Ok(Self {
            layout: Layout::new(settings.dir()?),
            budget: Budget::from_settings(&settings)?,
            settings,
            end: Instant::now() + deadline,
        })
    }

    /// What is left of the call's time, a second at least.
    fn left(&self) -> Duration {
        self.end
            .saturating_duration_since(Instant::now())
            .max(Duration::from_secs(1))
    }

    fn virsh(&self) -> Result<Virsh> {
        Virsh::new(&self.settings.libvirt)
    }

    /// The container runtime that holds the images.
    pub fn images(&self) -> Result<Runtime> {
        backend::images(&self.settings.images)
    }

    fn image_id(&self, runtime: &Runtime, reference: &str) -> Result<String> {
        let info: Option<ImageInfo> = serde_json::from_value(runtime.call(
            Request::Image {
                reference: reference.into(),
            },
            self.left(),
        )?)?;
        Ok(info.with_context(|| format!("No image {reference}"))?.id)
    }

    fn base(&self, reference: &str) -> Result<Base> {
        let runtime = self.images()?;
        let id = self.image_id(&runtime, reference)?;
        image::base_for(
            &self.layout,
            &self.budget,
            &Images {
                program: runtime.program,
            },
            &id,
        )
    }

    fn image_user(&self) -> Result<(u32, u32)> {
        Ok(image_uid(self.images()?.kind))
    }

    /// `exec`'s arguments for a command in `name`.
    fn exec_args(
        &self,
        name: &str,
        user: Option<&str>,
        workdir: Option<&Path>,
        terminal: Option<&Terminal>,
        command: &[String],
    ) -> exec::Args {
        exec::Args {
            name: name.into(),
            dir: self.layout.root().to_owned(),
            connect: self.settings.libvirt.clone(),
            user: user.map(str::to_owned),
            workdir: workdir.map(|path| path.display().to_string()),
            env: terminal.map(|t| t.env.clone()).unwrap_or_default(),
            tty: terminal.is_some(),
            // An empty command is a login shell, as `vendetta host shell` asks.
            command: if command.is_empty() {
                vec!["bash".into(), "-l".into()]
            } else {
                command.to_vec()
            },
        }
    }

    fn exec_argv(&self, args: &exec::Args) -> Result<Vec<String>> {
        let program = std::env::current_exe().context("This program's path")?;
        let mut argv = vec![program.display().to_string()];
        argv.extend(args.argv());
        Ok(argv)
    }

    /// Runs `args` in its VM, its output read. A VM that did not run it to
    /// its end is an error.
    fn exec_captured(&self, args: &exec::Args, deadline: Duration) -> Result<Ran> {
        let ended = Ended::new();
        let argv = self.exec_argv(&exec::Args {
            command: ended.wrap(&args.command),
            ..args.clone()
        })?;
        let mut command = Command::new(&argv[0]);
        command.args(&argv[1..]);
        ended.read(bounded(command, deadline)?)
    }

    /// Waits for `name`'s guest agent to run a command.
    fn wait_ready(&self, name: &str) -> Result<()> {
        let args = self.exec_args(name, Some("root"), None, None, &["true".into()]);
        let mut last = String::new();
        while Instant::now() < self.end {
            let attempt = self.left().min(Duration::from_secs(5));
            match self.exec_captured(&args, attempt) {
                Ok(ran) if ran.success() => return Ok(()),
                Ok(ran) => last = ran.stderr.trim().to_owned(),
                Err(error) => last = format!("{error:#}"),
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        // Said here: the log goes with a VM whose making failed.
        let console = self.layout.disks(name).join("console.log");
        let said = std::fs::read(&console).unwrap_or_default();
        let said = String::from_utf8_lossy(&said);
        bail!(
            "{name} started, but its guest agent did not answer in time ({}); its console, {}, ends: {}",
            last.lines().last().unwrap_or("no answer"),
            console.display(),
            said.trim_end().lines().last().unwrap_or("nothing")
        )
    }

    fn record(&self, name: &str, role: Role) -> Result<Record> {
        match Record::read(&self.layout, name)? {
            Some(record) if record.role == role => Ok(record),
            _ => bail!("No {} {name}", role.name()),
        }
    }

    /// The domain of `record`, on its base.
    fn domain_xml(&self, name: &str, record: &Record) -> Result<String> {
        let base = image::base(&self.layout, &record.image)?
            .with_context(|| format!("{name}'s base image is gone: recreate it"))?;
        let folder = self.layout.disks(name);
        let os = folder.join("os.qcow2");
        let seed = folder.join("seed.img");
        let console = folder.join("console.log");
        let home = folder.join(HOME_FILE);
        let socket = net::socket(name);
        let volumes: Vec<(PathBuf, String)> = record
            .volumes
            .iter()
            .map(|volume| (self.layout.volume(volume), volume::serial(volume)))
            .collect();
        let mut disks: Vec<Disk> = volumes
            .iter()
            .map(|(file, serial)| Disk {
                file,
                serial: serial.clone(),
            })
            .collect();
        if record.role == Role::Host {
            disks.push(Disk {
                file: &home,
                serial: HOME_SERIAL.into(),
            });
        }
        Ok(Domain {
            name,
            role: record.role,
            memory: record.memory,
            cpus: record.cpus,
            kernel: &base.kernel,
            initrd: &base.initrd,
            os: &os,
            seed: &seed,
            disks,
            network: record.network.then_some(socket.as_path()),
            console: &console,
        }
        .xml())
    }

    /// Writes `name`'s domain and defines it, replacing a stopped one (or
    /// starts it, transient, its network first).
    fn define(&self, virsh: &Virsh, name: &str, record: &Record) -> Result<()> {
        let path = self.layout.disks(name).join("domain.xml");
        vendetta_safe_fs::write_private(&path, self.domain_xml(name, record)?.as_bytes())?;
        if record.role == Role::Once {
            self.network(name, record, false)?;
            virsh.create(&path, self.left())
        } else {
            // libvirt takes a definition without the domain's uuid as another
            // domain: one defined, and stopped, is replaced.
            if virsh.state(name, self.left())?.is_some() {
                virsh.undefine(name, self.left())?;
            }
            virsh.define(&path, self.left())
        }
    }

    /// Starts `name`'s passt when it has a network.
    fn network(&self, name: &str, record: &Record, host_loopback: bool) -> Result<()> {
        if !record.network {
            return Ok(());
        }
        let passt =
            vendetta_provision::vm_settings::program(self.settings.passt.as_deref(), &["passt"]);
        net::start(&passt, name, record.role == Role::Host && host_loopback)
    }

    /// Starts a defined VM, its domain written again from its record and its
    /// network first, marked to start again after a crash or reboot.
    fn start(&self, virsh: &Virsh, name: &str, host_loopback: bool) -> Result<()> {
        let mut record =
            Record::read(&self.layout, name)?.with_context(|| format!("No VM {name}"))?;
        let host_loopback = record.role == Role::Host && host_loopback;
        if record.host_loopback != host_loopback {
            record.host_loopback = host_loopback;
            record.write(&self.layout, name)?;
        }
        let running = virsh.state(name, self.left())? == Some(Status::Running);
        if !running {
            self.define(virsh, name, &record)?;
        }
        self.network(name, &record, host_loopback)?;
        virsh.autostart(name, true, self.left())?;
        if !running {
            virsh.start(name, self.left())?;
        }
        self.wait_ready(name)
    }

    /// Powers `name` off through its guest, turned off past [`SHUTDOWN`];
    /// it stays off after a reboot.
    fn stop(&self, virsh: &Virsh, name: &str) -> Result<()> {
        ensure!(virsh.state(name, self.left())?.is_some(), "No VM {name}");
        virsh.autostart(name, false, self.left())?;
        self.power_off(virsh, name)?;
        net::stop(name)
    }

    fn power_off(&self, virsh: &Virsh, name: &str) -> Result<()> {
        if matches!(
            virsh.state(name, self.left())?,
            None | Some(Status::Stopped)
        ) {
            return Ok(());
        }
        let args = self.exec_args(
            name,
            Some("root"),
            None,
            None,
            &["systemctl".into(), "poweroff".into()],
        );
        // The connection drops as the guest goes down; its answer is moot.
        let _ = self.exec_captured(&args, Duration::from_secs(5).min(self.left()));
        let until = (Instant::now() + SHUTDOWN).min(self.end);
        if !virsh.wait_off(name, until)? {
            virsh.destroy(name, self.left())?;
        }
        Ok(())
    }

    /// Removes `name`'s domain and folder; the volumes stay.
    fn remove(&self, virsh: &Virsh, name: &str) -> Result<()> {
        virsh.destroy(name, self.left())?;
        virsh.undefine(name, self.left())?;
        net::remove(name)?;
        if self.layout.disks(name).try_exists()? {
            disk::remove(&self.layout, name)?;
        }
        Ok(())
    }

    /// Makes `name`'s disks, seed, and record, then defines and starts it;
    /// on failure before it runs, what was made is removed.
    fn make(
        &self,
        name: &str,
        record: Record,
        seed: &Seed,
        labels: &[(String, String)],
    ) -> Result<()> {
        let virsh = self.virsh()?;
        valid_name(name)?;
        ensure!(
            virsh.state(name, self.left())?.is_none() && !self.layout.disks(name).try_exists()?,
            "{name} already exists"
        );
        let made = (|| -> Result<()> {
            let base =
                image::base(&self.layout, &record.image)?.context("The base was not made")?;
            disk::os_disk(&self.layout, &self.budget, name, &base, record.disk)?;
            if record.role == Role::Host {
                disk::home_disk(&self.layout, &self.budget, name, (0, 0), record.disk)?;
            }
            seed::write(&self.layout.disks(name).join("seed.img"), seed)?;
            disk::write_labels(&self.layout, name, labels)?;
            record.write(&self.layout, name)?;
            self.define(&virsh, name, &record)
        })();
        if let Err(error) = made {
            let _ = self.remove(&virsh, name);
            return Err(error);
        }
        if record.role == Role::Once {
            return self.wait_ready(name);
        }
        let host_loopback = record.host_loopback;
        self.start(&virsh, name, host_loopback)
    }

    fn sizes(&self, memory: &str, cpus: Option<f64>) -> Result<(u64, u32)> {
        let memory = if memory.trim().is_empty() {
            bytes(&self.settings.memory)?
        } else {
            bytes(memory)?
        };
        let cpus = cpus
            .map(|cpus| cpus.ceil().max(1.0) as u32)
            .unwrap_or(self.settings.cpus);
        Ok((memory, cpus))
    }

    fn create_sandbox(&self, spec: Spec) -> Result<()> {
        ensure!(
            spec.binds.is_empty(),
            "{NOT_SUPPORTED}: a VM sandbox mounts nothing of this host's (binds)"
        );
        valid_name(&spec.name)?;
        let base = self.base(&spec.image)?;
        let owner = self.image_user()?;
        for wanted in &spec.volumes {
            if volume::labels(&self.layout, &wanted.volume)?.is_none() {
                volume::create(
                    &self.layout,
                    &self.budget,
                    &wanted.volume,
                    &[],
                    owner,
                    volume::DEFAULT_SIZE,
                )?;
            }
        }
        let (memory, cpus) = self.sizes(&spec.memory, spec.cpus)?;
        let seed = Seed {
            name: spec.name.clone(),
            hostname: spec.name.clone(),
            token: seed::token()?,
            env: spec.env.clone(),
            workdir: Some(spec.workdir.display().to_string()),
            pids: spec.pids,
            volumes: seed_volumes(&spec.volumes),
            config: None,
            enroll: None,
        };
        let record = Record {
            role: Role::Sandbox,
            image: base.meta.image_id.clone(),
            cpus,
            memory,
            disk: bytes(&self.settings.disk)?,
            volumes: spec.volumes.iter().map(|v| v.volume.clone()).collect(),
            network: true,
            host_loopback: false,
            seed: seed.clone(),
        };
        self.make(&spec.name, record, &seed, &spec.labels)
    }

    fn containers(&self, names: &[String]) -> Result<BTreeMap<String, Container>> {
        let mut found = BTreeMap::new();
        if names.is_empty() {
            return Ok(found);
        }
        let states = self.virsh()?.list(self.left())?;
        for name in names {
            let (Some(status), Some(record)) =
                (states.get(name), Record::read(&self.layout, name)?)
            else {
                continue;
            };
            if record.role != Role::Sandbox {
                continue;
            }
            found.insert(
                name.clone(),
                Container {
                    status: *status,
                    image: record.image,
                    labels: disk::labels(&self.layout, name)?,
                    lost: false,
                },
            );
        }
        Ok(found)
    }

    fn stats(&self, running: &[String], sized: &[String]) -> Result<BTreeMap<String, Stats>> {
        let mut found: BTreeMap<String, Stats> = BTreeMap::new();
        if !running.is_empty() {
            let virsh = self.virsh()?;
            let started = Instant::now();
            let first = virsh.domstats(running, self.left())?;
            std::thread::sleep(Duration::from_millis(250));
            let second = virsh.domstats(running, self.left())?;
            let elapsed = started.elapsed().as_nanos().max(1) as f64;
            for (name, now) in second {
                let Some(record) = Record::read(&self.layout, &name)? else {
                    continue;
                };
                let cpu = match (first.get(&name).and_then(|s| s.cpu_time), now.cpu_time) {
                    (Some(before), Some(after)) => {
                        Some(after.saturating_sub(before) as f64 / elapsed)
                    }
                    _ => None,
                };
                found.insert(
                    name,
                    Stats {
                        cpu,
                        memory: now.rss,
                        memory_limit: Some(record.memory),
                        disk: None,
                    },
                );
            }
        }
        for name in sized {
            if self.layout.disks(name).join(record::FILE).exists() {
                found.entry(name.clone()).or_default().disk =
                    Some(disk::allocated(&self.layout, name)?);
            }
        }
        Ok(found)
    }

    /// A throwaway run of `image`. Without volumes it is the image
    /// runtime's container; with them, a VM that has them attached, since
    /// an ext4 volume is never mounted by two at once: the running VM that
    /// has them, or a transient one removed after.
    pub fn call(&self, request: Request) -> Result<Value> {
        backend::call(self, request)
    }

    /// Whether VMs run here, and why not.
    pub fn support(&self) -> vendetta_provision::VmSupport {
        let qemu = format!("qemu-system-{}", qemu_arch());
        let virsh = match self.virsh() {
            Ok(virsh) => virsh,
            Err(error) => {
                return vendetta_provision::VmSupport {
                    available: false,
                    reason: Some(format!("{error:#}")),
                };
            }
        };
        let program = virsh.program.display().to_string();
        let found = support::probe(&[&qemu, "passt", &program]);
        if !found.available {
            return found;
        }
        match virsh.run(&["uri"], Duration::from_secs(10).min(self.left())) {
            Ok(ran) if ran.success() => found,
            Ok(ran) => vendetta_provision::VmSupport {
                available: false,
                reason: Some(format!(
                    "no libvirt session at {}: {}",
                    self.settings.libvirt,
                    ran.stderr.trim().lines().last().unwrap_or("no answer")
                )),
            },
            Err(error) => vendetta_provision::VmSupport {
                available: false,
                reason: Some(format!(
                    "no libvirt session at {}: {error:#}",
                    self.settings.libvirt
                )),
            },
        }
    }

    pub fn host(&self, request: HostRequest) -> Result<Value> {
        Ok(match request {
            HostRequest::Describe => {
                backend::host_description("vm", self.support(), &self.layout, &self.budget)?
            }
            // A run kind is asked this; a VM is none.
            HostRequest::Check { .. } => bail!("{NOT_SUPPORTED}: check"),
            HostRequest::Hosts => json!(self.hosts()?),
            HostRequest::Create { spec } => {
                self.create_host(spec)?;
                null()
            }
            HostRequest::Start {
                name,
                host_loopback,
            } => {
                let record = self.record(&name, Role::Host)?;
                let virsh = self.virsh()?;
                if virsh.state(&name, self.left())? != Some(Status::Running) {
                    self.forget_enrollment(&name, &record)?;
                }
                self.start(&virsh, &name, host_loopback)?;
                null()
            }
            HostRequest::Stop { name } => {
                self.record(&name, Role::Host)?;
                let virsh = self.virsh()?;
                let running = virsh.state(&name, self.left())? == Some(Status::Running);
                self.enrolled(&name, running);
                self.stop(&virsh, &name)?;
                null()
            }
            HostRequest::Update { name, image } => {
                self.update_host(&name, &image)?;
                null()
            }
            HostRequest::Destroy { name } => {
                self.record(&name, Role::Host)?;
                self.remove(&self.virsh()?, &name)?;
                null()
            }
            HostRequest::ExecCommand {
                name,
                user,
                command,
                terminal,
            } => {
                self.record(&name, Role::Host)?;
                let user = user.unwrap_or_else(|| "root".into());
                let args = self.exec_args(&name, Some(&user), None, terminal.as_ref(), &command);
                json!(Argv {
                    argv: self.exec_argv(&args)?
                })
            }
            // The host stage: the guest with rootless Podman and the worker's units.
            HostRequest::BuildCommand { tag, context, args } => {
                backend::build_command(&self.images()?, HOST_TARGET, &tag, &context, &args)
            }
        })
    }

    fn create_host(&self, spec: HostSpec) -> Result<()> {
        valid_name(&spec.name)?;
        let base = self.base(&spec.image)?;
        let (memory, cpus) = self.sizes(&spec.memory, Some(f64::from(spec.cpus)))?;
        let seed = Seed {
            name: spec.name.clone(),
            hostname: spec.name.clone(),
            token: seed::token()?,
            env: Vec::new(),
            workdir: None,
            pids: None,
            volumes: vec![SeedVolume {
                serial: HOME_SERIAL.into(),
                path: "/home".into(),
            }],
            config: Some(spec.config.clone()),
            enroll: Some(spec.enroll.clone()),
        };
        let record = Record {
            role: Role::Host,
            image: base.meta.image_id.clone(),
            cpus,
            memory,
            disk: bytes(&spec.disk)?,
            volumes: Vec::new(),
            network: true,
            host_loopback: spec.host_loopback,
            seed: seed.clone(),
        };
        self.make(&spec.name, record, &seed, &[])
    }

    fn update_host(&self, name: &str, image: &str) -> Result<()> {
        let mut record = self.record(name, Role::Host)?;
        let virsh = self.virsh()?;
        let running = virsh.state(name, self.left())? == Some(Status::Running);
        self.enrolled(name, running);
        let base = self.base(image)?;
        if running {
            self.power_off(&virsh, name)?;
        }
        disk::os_disk(&self.layout, &self.budget, name, &base, record.disk)?;
        record.image = base.meta.image_id.clone();
        record.write(&self.layout, name)?;
        self.forget_enrollment(name, &record)?;
        self.define(&virsh, name, &record)?;
        if running {
            self.start(&virsh, name, record.host_loopback)?;
        }
        Ok(())
    }

    /// Whether `name`'s worker has joined: marked here once its guest says so,
    /// and its seed rewritten without the enrollment.
    fn enrolled(&self, name: &str, running: bool) -> bool {
        let mark = self.layout.disks(name).join(record::ENROLLED);
        if mark.exists() {
            return true;
        }
        if !running {
            return false;
        }
        let args = self.exec_args(
            name,
            Some("root"),
            None,
            None,
            &["test".into(), "-e".into(), ENROLLED_MARK.into()],
        );
        let joined = self
            .exec_captured(&args, Duration::from_secs(5).min(self.left()))
            .is_ok_and(|ran| ran.success());
        if !joined || std::fs::write(&mark, b"").is_err() {
            return false;
        }
        // The seed loses the code at once; the disk is replaced, never written in place.
        if let Ok(Some(record)) = Record::read(&self.layout, name) {
            let _ = self.forget_enrollment(name, &record);
        }
        true
    }

    /// Once its worker joined, a host's seed loses the enrollment.
    fn forget_enrollment(&self, name: &str, record: &Record) -> Result<()> {
        if self.layout.disks(name).join(record::ENROLLED).exists() {
            seed::write(&self.layout.disks(name).join("seed.img"), &record.seed)?;
        }
        Ok(())
    }

    fn hosts(&self) -> Result<BTreeMap<String, HostInfo>> {
        let states = self.virsh()?.list(self.left())?;
        let mut hosts = BTreeMap::new();
        for name in record::names(&self.layout)? {
            let Some(record) = Record::read(&self.layout, &name)? else {
                continue;
            };
            if record.role != Role::Host {
                continue;
            }
            let Some(status) = states.get(&name).copied() else {
                continue;
            };
            hosts.insert(
                name.clone(),
                HostInfo {
                    status,
                    reason: None,
                    cpus: record.cpus,
                    memory: record.memory,
                    disk: record.disk,
                    disk_used: disk::allocated(&self.layout, &name)?,
                    image: record.image.clone(),
                    enrolled: self.enrolled(&name, status == Status::Running),
                },
            );
        }
        Ok(hosts)
    }
}

impl Backend for Vms {
    const WHAT: &'static str = "a VM";
    const STAYS: &'static str = "a VM sandbox runs on this host only, its image never moves";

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
    fn setup(&self, person: bool) -> Result<()> {
        if !person {
            setup::install(&self.settings.libvirt)?;
        }
        Ok(())
    }
    fn image_user(&self) -> Result<(u32, u32)> {
        Vms::image_user(self)
    }
    fn support(&self) -> vendetta_provision::VmSupport {
        Vms::support(self)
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
        self.record(name, Role::Sandbox)?;
        Vms::start(self, &self.virsh()?, name, false)
    }
    fn stop(&self, name: &str) -> Result<()> {
        self.record(name, Role::Sandbox)?;
        Vms::stop(self, &self.virsh()?, name)
    }
    fn remove(&self, name: &str, force: bool) -> Result<()> {
        let virsh = self.virsh()?;
        if let Some(record) = Record::read(&self.layout, name)? {
            ensure!(record.role == Role::Sandbox, "{name} is not a sandbox");
        }
        ensure!(
            force || virsh.state(name, Vms::left(self))? != Some(Status::Running),
            "{name} is running: stop it first"
        );
        Vms::remove(self, &virsh, name)
    }
    fn using_volume(&self, name: &str) -> Result<Option<String>> {
        self.using(|record| record.volumes.iter().any(|volume| volume == name))
    }
    fn using_image(&self, id: &str) -> Result<Option<String>> {
        self.using(|record| record.image == id)
    }
    fn holdings(&self) -> Result<Vec<Holding>> {
        let states = self.virsh()?.list(Vms::left(self))?;
        let mut running = Vec::new();
        for name in record::names(&self.layout)? {
            let Some(record) = Record::read(&self.layout, &name)? else {
                continue;
            };
            if states.get(&name) == Some(&Status::Running) {
                running.push(Holding {
                    serials: record.volumes.iter().map(|v| volume::serial(v)).collect(),
                    mounts: record.seed.volumes,
                    name,
                });
            }
        }
        Ok(running)
    }
    fn exec(
        &self,
        name: &str,
        user: Option<String>,
        workdir: Option<&Path>,
        command: Vec<String>,
    ) -> Result<Ran> {
        self.record(name, Role::Sandbox)?;
        let user = user.unwrap_or_else(|| IMAGE_USER.into());
        let args = self.exec_args(name, Some(&user), workdir, None, &command);
        self.exec_captured(&args, Vms::left(self))
    }
    fn exec_command(
        &self,
        name: &str,
        user: Option<String>,
        workdir: Option<&Path>,
        terminal: Option<Terminal>,
        command: Vec<String>,
    ) -> Result<Vec<String>> {
        let user = user.unwrap_or_else(|| IMAGE_USER.into());
        self.exec_argv(&self.exec_args(name, Some(&user), workdir, terminal.as_ref(), &command))
    }
    fn make_once(&self, name: &str, image: &str, volumes: &[Volume], network: bool) -> Result<()> {
        let base = self.base(image)?;
        let seed = Seed {
            name: name.into(),
            hostname: name.into(),
            token: seed::token()?,
            env: Vec::new(),
            workdir: None,
            pids: None,
            volumes: seed_volumes(volumes),
            config: None,
            enroll: None,
        };
        let record = Record {
            role: Role::Once,
            image: base.meta.image_id.clone(),
            cpus: 1,
            memory: ONCE_MEMORY,
            disk: bytes(&self.settings.disk)?,
            volumes: volumes.iter().map(|v| v.volume.clone()).collect(),
            network,
            host_loopback: false,
            seed: seed.clone(),
        };
        self.make(name, record, &seed, &[])
    }
    fn run_as(&self, name: &str, user: &str, command: Vec<String>) -> Result<Ran> {
        let args = self.exec_args(name, Some(user), None, None, &command);
        self.exec_captured(&args, Vms::left(self))
    }
    fn destroy_once(&self, name: &str) -> Result<()> {
        Vms::remove(self, &self.virsh()?, name)
    }
}

impl Vms {
    /// The VM whose record `uses` says yes to, if any.
    fn using(&self, uses: impl Fn(&Record) -> bool) -> Result<Option<String>> {
        for vm in record::names(&self.layout)? {
            if Record::read(&self.layout, &vm)?.is_some_and(|record| uses(&record)) {
                return Ok(Some(vm));
            }
        }
        Ok(None)
    }
}

fn seed_volumes(volumes: &[Volume]) -> Vec<SeedVolume> {
    volumes
        .iter()
        .map(|v| SeedVolume {
            serial: volume::serial(&v.volume),
            path: v.path.clone(),
        })
        .collect()
}

/// A VM's name: a domain, a folder, and a hostname.
pub fn valid_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 63
            && !name.starts_with(['-', '.'])
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_')),
        "A VM's name is letters, digits, -, ., and _, at most 63: {name:?}"
    );
    Ok(())
}

fn qemu_arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "aarch64",
        _ => "x86_64",
    }
}

#[cfg(test)]
mod tests;
