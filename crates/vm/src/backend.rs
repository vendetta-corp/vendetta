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
    Terminal, VmSupport, Volume, arch_name, find_on_path,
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
    /// `image`'s base, made when missing.
    fn prepare(&self, image: &str) -> Result<()>;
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
            pulls: None,
            sizes: false,
        }),
        Request::Containers { names } => json!(vms.containers(&names)?),
        Request::Stats { running, sized } => json!(vms.stats(&running, &sized)?),
        Request::Prepare { image, name } => {
            vms.prepare(&image)?;
            crate::disk::room(vms.layout(), vms.budget(), &name)?;
            null()
        }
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
        // A size it was not made with would need its file system resized too.
        Request::VolumeCreate { size: Some(_), .. } | Request::VolumeGrow { .. } => {
            bail!("{NOT_SUPPORTED}: {}'s volumes are of one size", V::WHAT)
        }
        Request::VolumeCreate {
            name, labels, user, ..
        } => {
            volume::create(
                vms.layout(),
                vms.budget(),
                &name,
                &labels,
                (user.uid, user.gid),
                volume::DEFAULT_SIZE,
            )?;
            null()
        }
        Request::Volume { name } => json!(volume::info(vms.layout(), &name)?),
        Request::VolumeRemove { name } => {
            if let Some(vm) = vms.using_volume(&name)? {
                bail!("Volume {name} is in use by {vm}");
            }
            volume::remove(vms.layout(), &name)?;
            null()
        }
        Request::ImageRemove { reference } => {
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
            arch: _,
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
        Request::SaveCommand { .. } | Request::LoadCommand | Request::PushCommand { .. } => {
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
            // Its connection is the guest's own, for as long as it runs.
            long_lived: _,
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
    user: ImageUser,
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
    // A guest knows its users by name, and these images have the one.
    let (uid, gid) = vms.image_user()?;
    ensure!(
        user == ImageUser { uid, gid },
        "{NOT_SUPPORTED}: {}'s image runs as {uid}:{gid}, not {user}",
        V::WHAT
    );
    if let Some(name) = holder(vms.holdings()?, volumes)? {
        return vms.run_as(&name, IMAGE_USER, command);
    }
    let name = format!("vendetta-once-{}", std::process::id());
    let ran = vms
        .make_once(&name, image, volumes, network)
        .and_then(|()| {
            let ran = vms.run_as(&name, IMAGE_USER, command)?;
            // What it wrote reaches the volumes' files before the VM goes.
            vms.run_as(&name, "root", vec!["sync".into()])?
                .checked("Syncing the volumes")?;
            Ok(ran)
        });
    let removed = vms.destroy_once(&name);
    let ran = ran?;
    removed?;
    Ok(ran)
}
