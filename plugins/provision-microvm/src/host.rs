//! The host contract (docs/plugins.md, "Writing a host provisioner"): a
//! micro VM with an OS disk over the `host` image's base and a home disk
//! (virtio serial `home`, mounted at `/home` by the seed) that outlives
//! updates. Its worker joins the coordinator from the seed on first boot.

use crate::{
    Vms,
    cli::Exec,
    machine::{self, Disk, HOME_SERIAL, Kind, Machine},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::time::Duration;
use vendetta_provision::{
    Argv, Status,
    host::{HostDescription, HostInfo, HostRequest, HostSpec, Hosts},
};
use vendetta_vm::{
    disk,
    seed::{self, Seed, SeedVolume},
    settings::bytes,
};

/// What the guest touches once its worker joined.
pub const ENROLLED: &str = "/var/lib/vendetta/enrolled";

impl Vms<'_> {
    pub(crate) fn host(&self, request: HostRequest) -> Result<Value> {
        Ok(match request {
            HostRequest::Describe => json!(HostDescription {
                kinds: vec!["microvm".into()],
                support: self.tools.support(),
                max_cpus: std::thread::available_parallelism()
                    .map(|cpus| cpus.get() as u32)
                    .unwrap_or(1),
                max_memory: total_memory(),
                budget: self.budget.report(&self.layout)?,
            }),
            HostRequest::Hosts => json!(self.hosts()?),
            HostRequest::Create { spec } => {
                self.create_host(spec)?;
                Value::Null
            }
            HostRequest::Start { name } => {
                self.host_machine(&name)?;
                self.start(&name)?;
                Value::Null
            }
            HostRequest::Stop { name } => {
                self.host_machine(&name)?;
                self.stop(&name)?;
                Value::Null
            }
            HostRequest::Update { name, image } => {
                self.update(&name, &image)?;
                Value::Null
            }
            HostRequest::Destroy { name } => {
                self.host_machine(&name)?;
                self.destroy(&name)?;
                Value::Null
            }
            HostRequest::ExecCommand {
                name,
                user,
                command,
                terminal,
            } => {
                self.host_machine(&name)?;
                let exec = self.exec(
                    &name,
                    Some(user.unwrap_or_else(|| "root".into())),
                    None,
                    terminal.map(|terminal| terminal.env),
                    command,
                )?;
                json!(Argv {
                    argv: exec.argv(&self.tools.this)
                })
            }
            HostRequest::BuildCommand { tag, context, args } => {
                self.build_command(crate::HOST_TARGET, &tag, &context, &args)?
            }
        })
    }

    fn host_machine(&self, name: &str) -> Result<Machine> {
        let machine = Machine::read(&self.layout, machine::valid_name(name)?)?;
        ensure!(
            machine.kind == Kind::Host,
            "{name} is a sandbox, not a host"
        );
        Ok(machine)
    }

    fn hosts(&self) -> Result<Hosts> {
        let machines = Machine::all(&self.layout, Kind::Host)?;
        let names: Vec<String> = machines.iter().map(|(name, _)| name.clone()).collect();
        let units = self.tools.systemd().units(&names)?;
        let mut hosts = Hosts::new();
        for (name, mut machine) in machines {
            let status = units
                .get(&name)
                .map(|unit| unit.status)
                .unwrap_or(Status::Stopped);
            if !machine.enrolled && status == Status::Running && self.joined(&name) {
                machine.enrolled = true;
                // The code is single use and spent: off the disk too.
                seed::write(&self.layout.disks(&name).join("seed.img"), &machine.seed)?;
                machine.write(&self.layout, &name)?;
            }
            hosts.insert(
                name.clone(),
                HostInfo {
                    status,
                    cpus: machine.cpus,
                    memory: machine.memory,
                    disk: machine.disk,
                    disk_used: disk::allocated(&self.layout, &name).unwrap_or(0),
                    image: machine.image,
                    enrolled: machine.enrolled,
                },
            );
        }
        Ok(hosts)
    }

    /// Whether `name`'s first boot ran its enrollment.
    fn joined(&self, name: &str) -> bool {
        let exec = Exec {
            dir: self.dir.clone(),
            name: name.to_owned(),
            user: Some("root".into()),
            workdir: None,
            env: Vec::new(),
            tty: false,
            command: vec!["test".into(), "-e".into(), ENROLLED.into()],
        };
        self.run_exec(&exec, Duration::from_secs(3).min(self.left()))
            .is_ok_and(|ran| ran.success())
    }

    fn create_host(&self, spec: HostSpec) -> Result<()> {
        let name = machine::valid_name(&spec.name)?.to_owned();
        ensure!(
            !Machine::exists(&self.layout, &name),
            "The micro VM {name} exists"
        );
        self.supported()?;
        let memory = bytes(&spec.memory)?;
        let size = bytes(&spec.disk)?;
        let made = (|| {
            let base = self.base(&spec.image)?;
            let os = disk::os_disk(&self.layout, &self.budget, &name, &base, size)?;
            let home = disk::home_disk(&self.layout, &self.budget, &name, (0, 0), size)?;
            let mut seed = Seed {
                name: name.clone(),
                hostname: name.clone(),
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
            let seed_path = self.layout.disks(&name).join("seed.img");
            seed::write(&seed_path, &seed)?;
            // The record keeps no enrollment code.
            seed.enroll = None;
            Machine {
                kind: Kind::Host,
                cpus: self.cpus(spec.cpus),
                memory,
                disk: size,
                image: base.meta.image_id.clone(),
                user: "root".into(),
                kernel: base.kernel,
                initrd: base.initrd,
                rootfs: base.rootfs,
                os,
                disks: vec![
                    Disk {
                        path: seed_path,
                        serial: seed::SERIAL.into(),
                        readonly: true,
                    },
                    Disk {
                        path: home,
                        serial: HOME_SERIAL.into(),
                        readonly: false,
                    },
                ],
                runtime: self.tools.runtime.join(&name),
                seed,
                enrolled: false,
                hypervisor: None,
                passt: None,
                network: true,
            }
            .write(&self.layout, &name)
        })();
        if let Err(error) = made {
            let _ = disk::remove(&self.layout, &name);
            return Err(error);
        }
        self.start(&name).inspect_err(|_| {
            let _ = self.destroy(&name);
        })
    }

    /// A new OS disk on `image`'s base, the home disk kept; started again
    /// when it ran.
    fn update(&self, name: &str, image: &str) -> Result<()> {
        let mut machine = self.host_machine(name)?;
        let running = self.tools.systemd().status(name)? != Status::Stopped;
        if running {
            self.stop(name)?;
        }
        let base = self.base(image)?;
        machine.os = disk::os_disk(&self.layout, &self.budget, name, &base, machine.disk)?;
        machine.image = base.meta.image_id.clone();
        machine.kernel = base.kernel;
        machine.initrd = base.initrd;
        machine.rootfs = base.rootfs;
        machine.write(&self.layout, name)?;
        if running {
            self.start(name)?;
        }
        Ok(())
    }
}

/// This host's RAM in bytes.
fn total_memory() -> u64 {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("MemTotal:"))
                .and_then(|rest| {
                    rest.trim()
                        .trim_end_matches("kB")
                        .trim()
                        .parse::<u64>()
                        .ok()
                })
        })
        .map(|kib| kib * 1024)
        .unwrap_or(0)
}
