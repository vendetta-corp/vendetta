//! What a VM provisioner answers alike, whatever runs its VMs: the image
//! runtime, the requests that only differ in how a VM starts, stops, or runs a
//! command ([`Backend`], answered by [`call`]), and a one-off run with volumes
//! ([`run_once`]).

use crate::{budget::Budget, layout::Layout, seed::SeedVolume, volume};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_provision::{
    Argv, Bind, Container, Description, Endpoint, ImageInfo, ImageUser, Ran, Request, Spec, Stats,
    Terminal, VmSupport, Volume, VolumeInfo, arch_name, find_on_path,
    host::HostDescription,
    host::NOT_SUPPORTED,
    oci::{Kind, Runtime},
};

/// The Dockerfile stage a sandbox VM's image is built from.
pub const GUEST_TARGET: &str = "guest";
/// The stage a host VM's image is built from.
pub const HOST_TARGET: &str = "host";
/// The image's user inside a VM, by name.
pub const IMAGE_USER: &str = "agent";
/// A one-off run's VM's memory.
pub const ONCE_MEMORY: u64 = 1 << 30;

/// The container runtime `named` (`[vms] images`) that holds the images: on
/// PATH unless a path.
pub fn images(named: &str) -> Result<Runtime> {
    let named = named.trim();
    let program = if named.contains('/') {
        PathBuf::from(named)
    } else {
        find_on_path(named).with_context(|| format!("{named} is not on PATH ([vms] images)"))?
    };
    let file = program.file_name().unwrap_or_default().to_string_lossy();
    let kind = if file.contains("docker") {
        Kind::Docker
    } else {
        Kind::Podman
    };
    Ok(Runtime {
        kind,
        program,
        ssh: None,
    })
}

/// `{argv}`: `runtime`'s build of the Dockerfile's `target` stage.
pub fn build_command(
    runtime: &Runtime,
    target: &str,
    tag: &str,
    context: &Path,
    args: &[(String, String)],
) -> Value {
    let mut arguments = runtime.build_arguments(tag, context, args);
    arguments.splice(1..1, ["--target".to_owned(), target.to_owned()]);
    json!(Argv {
        argv: runtime.argv(arguments, false)
    })
}

/// This host's RAM in bytes.
pub fn total_memory() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find(|line| line.starts_with("MemTotal:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib * 1024)
}

/// What a host provisioner says of this host: VMs of `kind`, and what they may take.
pub fn host_description(
    kind: &str,
    support: VmSupport,
    layout: &Layout,
    budget: &Budget,
) -> Result<Value> {
    Ok(json!(HostDescription {
        kinds: vec![kind.into()],
        support,
        max_cpus: std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1),
        max_memory: total_memory().unwrap_or(0),
        budget: budget.report(layout)?,
    }))
}

/// A running VM that may hold volumes: the serials of the volumes attached,
/// and where its seed mounts them.
pub struct Holding {
    pub name: String,
    pub serials: Vec<String>,
    pub mounts: Vec<SeedVolume>,
}

/// The VM of `running` that has all of `volumes` at their paths; none when
/// none has any. One with some of them, or one elsewhere, refuses.
pub fn holder(running: Vec<Holding>, volumes: &[Volume]) -> Result<Option<String>> {
    for vm in running {
        let shared: Vec<&Volume> = volumes
            .iter()
            .filter(|wanted| vm.serials.contains(&volume::serial(&wanted.volume)))
            .collect();
        if shared.is_empty() {
            continue;
        }
        for wanted in &shared {
            let serial = volume::serial(&wanted.volume);
            ensure!(
                vm.mounts
                    .iter()
                    .any(|mount| mount.serial == serial && mount.path == wanted.path),
                "{} is in use by {}, mounted elsewhere: stop it first",
                wanted.volume,
                vm.name
            );
        }
        ensure!(
            shared.len() == volumes.len(),
            "{} has some of these volumes: stop it first",
            vm.name
        );
        return Ok(Some(vm.name));
    }
    Ok(None)
}

/// What differs between VM provisioners.
pub trait Backend {
    /// Its VMs in refusals: "a VM", "a micro VM".
    const WHAT: &'static str;
    /// Why its sandboxes' images are never saved or loaded.
    const STAYS: &'static str;

    /// What is left of the request's deadline.
    fn left(&self) -> Duration;
    fn layout(&self) -> &Layout;
    fn budget(&self) -> &Budget;
    fn images(&self) -> Result<Runtime>;
    fn setup(&self, person: bool) -> Result<()>;
    fn image_user(&self) -> Result<(u32, u32)>;
    fn support(&self) -> VmSupport;
    fn containers(&self, names: &[String]) -> Result<BTreeMap<String, Container>>;
    fn stats(&self, running: &[String], sized: &[String]) -> Result<BTreeMap<String, Stats>>;
    fn create(&self, spec: Spec) -> Result<()>;
    fn start(&self, name: &str) -> Result<()>;
    fn stop(&self, name: &str) -> Result<()>;
    fn remove(&self, name: &str, force: bool) -> Result<()>;
    /// The VM whose record names volume `name`, if any.
    fn using_volume(&self, name: &str) -> Result<Option<String>>;
    /// The VM whose record names image `id`, if any.
    fn using_image(&self, id: &str) -> Result<Option<String>>;
    /// The running VMs that may hold volumes, in the order to look.
    fn holdings(&self) -> Result<Vec<Holding>>;
    /// Runs `command` in sandbox `name`, its output read.
    fn exec(
        &self,
        name: &str,
        user: Option<String>,
        workdir: Option<&Path>,
        command: Vec<String>,
    ) -> Result<Ran>;
    /// The command line that runs `command` in sandbox `name`.
    fn exec_command(
        &self,
        name: &str,
        user: Option<String>,
        workdir: Option<&Path>,
        terminal: Option<Terminal>,
        command: Vec<String>,
    ) -> Result<Vec<String>>;
    /// Whether this provisioner's own record says that `name` is a one-off run's VM.
    fn is_once(&self, name: &str) -> Result<bool>;
    /// Makes and starts `name`, a one-off run's VM.
    fn make_once(&self, name: &str, image: &str, volumes: &[Volume], network: bool) -> Result<()>;
    /// Runs `command` in `name` as `user`, its output read.
    fn run_as(&self, name: &str, user: &str, command: Vec<String>) -> Result<Ran>;
    /// Removes `name`, a one-off run's VM.
    fn destroy_once(&self, name: &str) -> Result<()>;
}

/// Answers `request` through `vms`.
pub fn call<V: Backend>(vms: &V, request: Request) -> Result<Value> {
    let null = || Value::Null;
    Ok(match request {
        Request::Setup { person } => {
            vms.setup(person)?;
            null()
        }
        Request::ImageUser => {
            let (uid, gid) = vms.image_user()?;
            json!(ImageUser { uid, gid })
        }
        Request::Describe => json!(Description {
            os: "linux".into(),
            arch: arch_name(std::env::consts::ARCH),
            no_binds: true,
            vm: Some(vms.support()),
        }),
        Request::Containers { names } => json!(vms.containers(&names)?),
        Request::Stats { running, sized } => json!(vms.stats(&running, &sized)?),
        Request::Create { spec } => {
            vms.create(spec)?;
            null()
        }
        Request::Start { name } => {
            vms.start(&name)?;
            null()
        }
        Request::Stop { name } => {
            vms.stop(&name)?;
            null()
        }
        Request::Remove { name, force } => {
            vms.remove(&name, force)?;
            null()
        }
        Request::VolumeCreate { name, labels } => {
            volume::create(
                vms.layout(),
                vms.budget(),
                &name,
                &labels,
                vms.image_user()?,
                volume::DEFAULT_SIZE,
            )?;
            null()
        }
        Request::Volume { name } => {
            json!(volume::labels(vms.layout(), &name)?.map(|labels| VolumeInfo { labels }))
        }
        Request::VolumeRemove { name } => {
            remove_cut(vms)?;
            if let Some(vm) = vms.using_volume(&name)? {
                bail!("Volume {name} is in use by {vm}");
            }
            volume::remove(vms.layout(), &name)?;
            null()
        }
        Request::ImageRemove { reference } => {
            remove_cut(vms)?;
            let images = vms.images()?;
            let found: Option<ImageInfo> = serde_json::from_value(images.call(
                Request::Image {
                    reference: reference.clone(),
                },
                vms.left(),
            )?)?;
            if let Some(found) = found
                && let Some(vm) = vms.using_image(&found.id)?
            {
                bail!("{reference} is in use by {vm}");
            }
            images.call(Request::ImageRemove { reference }, vms.left())?;
            crate::image::prune(vms.layout())?;
            null()
        }
        Request::RunOnce {
            image,
            entrypoint,
            args,
            binds,
            volumes,
            network,
            user,
        } if !volumes.is_empty() => json!(run_once(
            vms,
            RunOnceSpec {
                image: &image,
                entrypoint,
                args,
                binds: &binds,
                volumes: &volumes,
                network,
                user,
            },
        )?),
        request @ (Request::Image { .. }
        | Request::ImageLabel { .. }
        | Request::ImageTag { .. }
        | Request::Images
        | Request::RunOnce { .. }
        | Request::PullCommand { .. }) => vms.images()?.call(request, vms.left())?,
        // A sandbox VM boots the image's `guest` stage.
        Request::BuildCommand { tag, context, args } => {
            build_command(&vms.images()?, GUEST_TARGET, &tag, &context, &args)
        }
        Request::SaveCommand { .. } | Request::LoadCommand => {
            bail!("{NOT_SUPPORTED}: {}", V::STAYS)
        }
        Request::Endpoint => json!(Endpoint { socket: None }),
        Request::Exec {
            name,
            user,
            workdir,
            command,
        } => json!(vms.exec(&name, user, workdir.as_deref(), command)?),
        Request::ExecCommand {
            name,
            user,
            workdir,
            command,
            terminal,
        } => json!(Argv {
            argv: vms.exec_command(&name, user, workdir.as_deref(), terminal, command)?
        }),
    })
}

struct RunOnceSpec<'a> {
    image: &'a str,
    entrypoint: String,
    args: Vec<String>,
    binds: &'a [Bind],
    volumes: &'a [Volume],
    network: bool,
    user: Option<String>,
}

/// The one-off VM of the provisioner `pid`.
fn once_name(pid: u32) -> String {
    format!("vendetta-once-{pid}")
}

/// Removes `name` if it is a one-off run's by this provisioner's own record. With none, or
/// another's, it stays: both VM provisioners' VMs are in one folder, and a sandbox or a
/// host may have such a name.
fn remove_once<V: Backend>(vms: &V, name: &str) -> Result<()> {
    if vms.is_once(name)? {
        vms.destroy_once(name)?;
    }
    Ok(())
}

/// Removes the one-off VMs whose provisioner is gone, cut before it could: each keeps
/// its base, and may hold volumes, which it would keep from being removed.
fn remove_cut<V: Backend>(vms: &V) -> Result<()> {
    for name in crate::disk::names(vms.layout())? {
        let pid = name.rsplit('-').next().and_then(|pid| pid.parse().ok());
        let Some(pid) = pid.filter(|pid| once_name(*pid) == name) else {
            continue;
        };
        // One of this process's number is not its own: it has made none yet.
        let gone = pid == std::process::id() || !vendetta_protocol_rt::process::alive(pid);
        if gone && let Err(error) = remove_once(vms, &name) {
            eprintln!("Removing {name}, which a cut run left: {error:#}");
        }
    }
    Ok(())
}

/// `run_once` with volumes: in the running VM that has them at the same
/// paths, else in a throwaway VM, synced and removed after. An ext4 volume is
/// never attached to two running VMs.
fn run_once<V: Backend>(vms: &V, spec: RunOnceSpec<'_>) -> Result<Ran> {
    let RunOnceSpec {
        image,
        entrypoint,
        args,
        binds,
        volumes,
        network,
        user,
    } = spec;
    ensure!(
        binds.is_empty(),
        "{NOT_SUPPORTED}: {} mounts nothing of this host's (binds)",
        V::WHAT
    );
    let mut command = vec![entrypoint];
    command.extend(args);
    let user = user.unwrap_or_else(|| IMAGE_USER.into());
    remove_cut(vms)?;
    if let Some(name) = holder(vms.holdings()?, volumes)? {
        return vms.run_as(&name, &user, command);
    }
    let name = once_name(std::process::id());
    let ran = vms
        .make_once(&name, image, volumes, network)
        .and_then(|()| {
            let ran = vms.run_as(&name, &user, command)?;
            // What it wrote reaches the volumes' files before the VM goes.
            vms.run_as(&name, "root", vec!["sync".into()])?
                .checked("Syncing the volumes")?;
            Ok(ran)
        });
    // Not made when there was one of its name, which may be anyone's.
    let removed = remove_once(vms, &name);
    let ran = ran?;
    removed?;
    Ok(ran)
}
