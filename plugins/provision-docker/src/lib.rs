//! Docker and rootless Podman as sandbox provisioners, through the subset of
//! their CLIs both share, on this host or over SSH (`ssh.rs`). Every
//! difference between Docker and Podman is in this file.

pub mod ssh;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use vendetta_provision::{
    Argv, Bind, Call, Container, Description, Endpoint, ImageEntry, ImageInfo, ImageUser,
    Provisioner, Ran, Request, Spec, Status, VolumeInfo, arch_name, bounded, find_on_path, strings,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Rootful Docker: the owner's, whose group is root-equivalent.
    Docker,
    /// Rootless Podman, for an instance under another Linux user.
    Podman,
}

impl Kind {
    pub fn program(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
        }
    }
}

/// Whether this is a host the host image made (`vendetta-guest install host`):
/// a VM's or a machine's, whose sandboxes mount nothing of it.
fn image_host() -> bool {
    std::fs::read_to_string("/etc/vendetta-guest/kind").is_ok_and(|kind| kind.trim() == "host")
}

pub struct Oci {
    pub kind: Kind,
}

/// The runtime for one call.
pub struct Runtime {
    pub kind: Kind,
    pub program: PathBuf,
    /// The host it runs on, else this host.
    pub ssh: Option<ssh::Ssh>,
}

impl Oci {
    pub fn new(kind: Kind) -> Self {
        Self { kind }
    }

    fn runtime(&self, program: Option<&Path>) -> Result<Runtime> {
        let program = match program {
            Some(path) => path.to_owned(),
            None => find_on_path(self.kind.program())
                .with_context(|| format!("{} is not on PATH", self.kind.program()))?,
        };
        Ok(Runtime {
            kind: self.kind,
            program,
            ssh: None,
        })
    }
}

impl Provisioner for Oci {
    fn call(&self, call: Call) -> Result<Value> {
        let deadline = call.deadline();
        let runtime = self.runtime(call.program.as_deref())?;
        runtime.call(call.request, deadline)
    }
}

/// The image's user id inside. Docker has no user namespace here, so the
/// image's user is the owner's own uid; Podman maps the owner to 1000.
pub fn image_uid(kind: Kind) -> (u32, u32) {
    match kind {
        // SAFETY: getuid and getgid have no failure mode and read no memory.
        Kind::Docker => unsafe { (libc::getuid(), libc::getgid()) },
        Kind::Podman => (1000, 1000),
    }
}

fn status(text: &str) -> Status {
    vendetta_provision::container_status(text)
}

const INSPECT_FORMAT: &str = "{{.Name}}\t{{.State.Status}}\t{{.Image}}\t{{json .Config.Labels}}";

fn labels(text: &str) -> Option<BTreeMap<String, String>> {
    match serde_json::from_str::<Option<BTreeMap<String, String>>>(text.trim()) {
        Ok(labels) => Some(labels.unwrap_or_default()),
        Err(_) => None,
    }
}

/// One inspect line: the container's name (Docker writes it with a leading
/// slash) and what it is doing.
fn parse_inspect(text: &str) -> Option<(String, Container)> {
    let mut fields = text.trim_end_matches('\n').splitn(4, '\t');
    let name = fields.next()?.trim_start_matches('/').to_owned();
    let container = Container {
        status: status(fields.next()?),
        image: fields.next()?.to_owned(),
        labels: labels(fields.next()?)?,
    };
    Some((name, container))
}

fn parse_description(text: &str) -> Option<Description> {
    let line = text.lines().find(|line| !line.trim().is_empty())?;
    let (os, arch) = line.trim().split_once('\t')?;
    (!os.is_empty() && !arch.is_empty()).then(|| Description {
        os: os.to_ascii_lowercase(),
        arch: arch_name(arch),
        ..Description::default()
    })
}

fn missing(error: &str) -> bool {
    error.contains("no such") || error.contains("not found")
}

/// A line Podman warns on, such as a host with no systemd user session.
fn warning(line: &str) -> bool {
    line.contains("level=warning")
}

fn null() -> Value {
    Value::Null
}

/// The Dockerfile's stages that hold the image's programs; a build names the
/// context for each, so they are never compiled or cached as stages.
const BINARY_STAGES: [&str; 3] = ["binaries", "guest-binaries", "host-binaries"];

impl Runtime {
    pub fn command(&self, arguments: &[String]) -> Command {
        if let Some(ssh) = &self.ssh {
            return ssh.command(&self.program, arguments);
        }
        let mut command = Command::new(&self.program);
        command.args(arguments);
        if let Some(directory) = self.session_runtime() {
            command.env("XDG_RUNTIME_DIR", directory);
        }
        command
    }

    /// Rootless Podman keeps its containers' state (runc's included) under
    /// `XDG_RUNTIME_DIR`: always the login session's, whatever the caller's
    /// says, or a container started from one environment is lost to another.
    fn session_runtime(&self) -> Option<PathBuf> {
        use std::os::unix::fs::MetadataExt;
        if self.kind != Kind::Podman || self.ssh.is_some() {
            return None;
        }
        // SAFETY: getuid has no failure mode and reads no memory.
        let uid = unsafe { libc::getuid() };
        let directory = PathBuf::from(format!("/run/user/{uid}"));
        std::fs::metadata(&directory)
            .is_ok_and(|meta| meta.is_dir() && meta.uid() == uid)
            .then_some(directory)
    }

    /// The whole argv of `arguments`, for a caller that runs it: a host
    /// terminal, the link, a build.
    pub fn argv(&self, arguments: Vec<String>, terminal: bool) -> Vec<String> {
        if let Some(ssh) = &self.ssh {
            return ssh.argv(&self.program, &arguments, terminal);
        }
        let mut command = Vec::new();
        if let Some(directory) = self.session_runtime() {
            command.extend([
                "/usr/bin/env".to_owned(),
                format!("XDG_RUNTIME_DIR={}", directory.display()),
            ]);
        }
        command.push(self.program.display().to_string());
        command.extend(arguments);
        command
    }

    /// The runtime's Engine API socket on this host, as its own CLI
    /// would reach it: `DOCKER_HOST` or the context's host for Docker,
    /// `CONTAINER_HOST` or its remote socket for Podman. None over ssh, for
    /// a TCP host, or for a socket nothing listens on.
    fn endpoint(&self, deadline: Duration) -> Option<PathBuf> {
        if self.ssh.is_some() {
            return None;
        }
        let (variable, arguments) = match self.kind {
            Kind::Docker => (
                "DOCKER_HOST",
                strings(&[
                    "context",
                    "inspect",
                    "--format",
                    "{{.Endpoints.docker.Host}}",
                ]),
            ),
            Kind::Podman => (
                "CONTAINER_HOST",
                strings(&["info", "--format", "{{.Host.RemoteSocket.Path}}"]),
            ),
        };
        let host = match std::env::var(variable) {
            Ok(host) if !host.is_empty() => host,
            _ => self
                .checked(&arguments, "Reading the runtime's socket", deadline)
                .ok()?,
        };
        let host = host.trim();
        let path = PathBuf::from(host.strip_prefix("unix://").unwrap_or(host));
        // Something must answer on it: Podman names its socket whether or not
        // its service listens.
        (path.is_absolute() && std::os::unix::net::UnixStream::connect(&path).is_ok())
            .then_some(path)
    }

    /// Runs one runtime call, killing it past `deadline`.
    pub fn output(&self, arguments: &[String], deadline: Duration) -> Result<Ran> {
        let ran = bounded(self.command(arguments), deadline).with_context(|| {
            format!(
                "{} {}",
                self.kind.program(),
                arguments.first().map(String::as_str).unwrap_or("")
            )
        })?;
        if let Some(ssh) = &self.ssh {
            ssh::reached(ssh, &ran)?;
        }
        Ok(ran)
    }

    fn checked(&self, arguments: &[String], what: &str, deadline: Duration) -> Result<String> {
        self.output(arguments, deadline)?.checked(what)
    }

    /// Every image with its tags and layers. One removed between the two
    /// calls is left out.
    fn images(&self, deadline: Duration) -> Result<Vec<ImageEntry>> {
        let ids = self.checked(
            &strings(&["images", "--quiet", "--no-trunc"]),
            "Listing the images",
            deadline,
        )?;
        let mut ids: Vec<String> = ids.split_whitespace().map(str::to_owned).collect();
        ids.sort();
        ids.dedup();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut arguments = strings(&[
            "image",
            "inspect",
            "--format",
            "{{.Id}}\t{{json .RepoTags}}\t{{json .RootFS.Layers}}",
        ]);
        arguments.extend(ids);
        let output = self.output(&arguments, deadline)?;
        Ok(parse_images(&output.stdout))
    }

    pub fn call(&self, request: Request, deadline: Duration) -> Result<Value> {
        let unit = |result: Result<String>| result.map(|_| null());
        Ok(match request {
            Request::Setup { person } => {
                enable_restart(self.kind, person)?;
                null()
            }
            Request::ImageUser => {
                let (uid, gid) = image_uid(self.kind);
                json!(ImageUser { uid, gid })
            }
            Request::Describe => json!(self.describe(deadline)?),
            Request::Containers { names } => json!(self.containers(&names, deadline)?),
            Request::Create { spec } => unit(self.checked(
                &self.run_arguments(&spec),
                "Starting the container",
                deadline,
            ))?,
            Request::Start { name } => {
                unit(self.checked(&strings(&["start", &name]), "Starting", deadline))?
            }
            Request::Stop { name } => {
                unit(self.checked(&strings(&["stop", &name]), "Stopping", deadline))?
            }
            Request::Remove { name, force } => {
                let mut arguments = strings(&["rm"]);
                if force {
                    arguments.push("--force".into());
                }
                arguments.push(name);
                unit(self.checked(&arguments, "Removing the container", deadline))?
            }
            Request::VolumeCreate { name, labels } => {
                let mut arguments = strings(&["volume", "create"]);
                arguments.extend(
                    labels
                        .iter()
                        .map(|(key, value)| format!("--label={key}={value}")),
                );
                arguments.push(name);
                unit(self.checked(&arguments, "Creating a volume", deadline))?
            }
            Request::Volume { name } => json!(self.volume(&name, deadline)?),
            Request::VolumeRemove { name } => unit(self.checked(
                &strings(&["volume", "rm", &name]),
                "Removing a volume",
                deadline,
            ))?,
            Request::Image { reference } => {
                let output = self.output(
                    &strings(&["image", "inspect", "--format", "{{.Id}}", &reference]),
                    deadline,
                )?;
                json!(output.success().then(|| ImageInfo {
                    id: output.stdout.trim().to_owned()
                }))
            }
            Request::ImageLabel { reference, label } => json!(
                self.checked(
                    &strings(&[
                        "image",
                        "inspect",
                        "--format",
                        &format!("{{{{index .Config.Labels \"{label}\"}}}}"),
                        &reference,
                    ]),
                    "Reading the image's labels",
                    deadline,
                )?
                .trim()
                .trim_start_matches("<no value>")
            ),
            Request::ImageTag { source, target } => unit(self.checked(
                &strings(&["tag", &source, &target]),
                "Tagging the image",
                deadline,
            ))?,
            Request::ImageRemove { reference } => unit(self.checked(
                &strings(&["image", "rm", &reference]),
                "Removing the image",
                deadline,
            ))?,
            Request::Images => json!(self.images(deadline)?),
            Request::RunOnce {
                image,
                entrypoint,
                args,
                binds,
                volumes,
                network,
                user,
            } => json!(self.output(
                &self.run_once_arguments(
                    &image,
                    &entrypoint,
                    &args,
                    &binds,
                    &volumes,
                    network,
                    user.as_deref(),
                ),
                deadline
            )?),
            Request::Exec {
                name,
                user,
                workdir,
                command,
            } => json!(self.output(
                &self.exec_arguments(&name, user.as_deref(), workdir.as_deref(), None, &command),
                deadline
            )?),
            Request::BuildCommand { tag, context, args } => {
                ensure!(
                    self.ssh.is_none(),
                    "A host's image is copied from this host's, never built there"
                );
                json!(Argv {
                    argv: self.argv(self.build_arguments(&tag, &context, &args), false)
                })
            }
            Request::PullCommand { reference } => json!(Argv {
                argv: self.argv(strings(&["pull", &reference]), false)
            }),
            Request::SaveCommand { reference } => json!(Argv {
                argv: self.argv(strings(&["save", &reference]), false)
            }),
            Request::LoadCommand => json!(Argv {
                argv: self.argv(strings(&["load"]), false)
            }),
            Request::Endpoint => json!(Endpoint {
                socket: self.endpoint(deadline),
            }),
            Request::Stats { running, sized } => json!(self.stats(&running, &sized, deadline)?),
            Request::ExecCommand {
                name,
                user,
                workdir,
                command,
                terminal,
            } => json!(Argv {
                argv: self.argv(
                    self.exec_arguments(
                        &name,
                        user.as_deref(),
                        workdir.as_deref(),
                        terminal.as_ref().map(|terminal| terminal.env.as_slice()),
                        &command
                    ),
                    terminal.is_some()
                )
            }),
        })
    }

    /// The OS and architecture its containers run: the runtime's host's,
    /// asked of the runtime, so a host answers for itself.
    pub fn describe(&self, deadline: Duration) -> Result<Description> {
        let format = match self.kind {
            Kind::Docker => "{{.OSType}}\t{{.Architecture}}",
            Kind::Podman => "{{.Host.OS}}\t{{.Host.Arch}}",
        };
        let text = self.checked(
            &strings(&["info", "--format", format]),
            "Reading the runtime's platform",
            deadline,
        )?;
        parse_description(&text).context("Unexpected info output")
    }

    /// Every named container that exists, in one call.
    pub fn containers(
        &self,
        names: &[String],
        deadline: Duration,
    ) -> Result<HashMap<String, Container>> {
        if names.is_empty() {
            return Ok(HashMap::new());
        }
        let mut arguments = strings(&["container", "inspect", "--format", INSPECT_FORMAT]);
        arguments.extend(names.iter().cloned());
        let output = self.output(&arguments, deadline)?;
        let found: HashMap<String, Container> = output
            .stdout
            .lines()
            .filter_map(parse_inspect)
            .filter(|(name, _)| names.contains(name))
            .collect();
        if !output.success() {
            let error = output.stderr.to_ascii_lowercase();
            // Missing containers are not a failure; anything else is.
            let all_missing = error
                .lines()
                .filter(|line| !line.trim().is_empty() && !warning(line))
                .all(missing);
            ensure!(
                all_missing,
                "{} inspect failed: {}",
                self.kind.program(),
                output.stderr.trim()
            );
        }
        Ok(found)
    }

    /// Each running container's CPU and memory, and the writable layer of
    /// each sized one: `stats` takes about a second, as the runtime samples
    /// CPU twice; `ps --size` walks each layer, so the core asks rarely.
    fn stats(
        &self,
        running: &[String],
        sized: &[String],
        deadline: Duration,
    ) -> Result<BTreeMap<String, vendetta_provision::Stats>> {
        let mut found: BTreeMap<String, vendetta_provision::Stats> = BTreeMap::new();
        if !running.is_empty() {
            let mut arguments = strings(&[
                "stats",
                "--no-stream",
                "--format",
                "{{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}",
            ]);
            arguments.extend(running.iter().cloned());
            let output = self.output(&arguments, deadline)?;
            for (name, stats) in parse_stats(&output.stdout) {
                if running.contains(&name) {
                    found.insert(name, stats);
                }
            }
        }
        if !sized.is_empty() {
            let output = self.checked(
                &strings(&["ps", "--all", "--size", "--format", "{{.Names}}\t{{.Size}}"]),
                "Sizing the containers",
                deadline,
            )?;
            for (name, disk) in parse_sizes(&output) {
                if sized.contains(&name) {
                    found.entry(name).or_default().disk = Some(disk);
                }
            }
        }
        Ok(found)
    }

    /// A volume's labels, or `None` when there is none.
    fn volume(&self, volume: &str, deadline: Duration) -> Result<Option<VolumeInfo>> {
        let output = self.output(
            &strings(&["volume", "inspect", "--format", "{{json .Labels}}", volume]),
            deadline,
        )?;
        if !output.success() {
            return Ok(None);
        }
        let labels = labels(&output.stdout).context("Unexpected volume inspect output")?;
        Ok(Some(VolumeInfo { labels }))
    }

    fn user_namespace(&self, arguments: &mut Vec<String>) {
        // The owner is uid 1000 inside, so binds' files stay theirs. An SSH
        // host's or a VM or machine host's sandboxes bind nothing, and keep-id
        // has rootless Podman copy and re-own the whole image for each new one
        // (seconds here, minutes on a small host), so they run in Podman's own
        // mapping.
        if self.kind == Kind::Podman && self.ssh.is_none() && !image_host() {
            arguments.push("--userns=keep-id:uid=1000,gid=1000".into());
        }
    }

    pub fn build_arguments(
        &self,
        tag: &str,
        context: &Path,
        args: &[(String, String)],
    ) -> Vec<String> {
        let (uid, gid) = image_uid(self.kind);
        let mut arguments = strings(&["build", "--tag", tag]);
        let user = [
            ("UID".to_owned(), uid.to_string()),
            ("GID".into(), gid.to_string()),
        ];
        for (name, value) in user.iter().chain(args) {
            arguments.extend(["--build-arg".into(), format!("{name}={value}")]);
        }
        // The context's programs stand in for the stages that compile them:
        // read in place, with no layer of their own for the cache to reuse.
        for stage in BINARY_STAGES {
            arguments.extend([
                "--build-context".into(),
                format!("{stage}={}", context.display()),
            ]);
        }
        arguments.push(context.display().to_string());
        arguments
    }

    /// `run -d` for a sandbox's container: no ports, no extra networks.
    pub fn run_arguments(&self, spec: &Spec) -> Vec<String> {
        let mut arguments = strings(&["run", "--detach", "--init"]);
        arguments.extend([
            format!("--name={}", spec.name),
            format!("--hostname={}", spec.name),
            // Podman's restart unit starts only `always` at boot; while it
            // runs, Podman treats both alike, and a stop stays a stop.
            match self.kind {
                Kind::Docker => "--restart=unless-stopped",
                Kind::Podman => "--restart=always",
            }
            .into(),
            format!("--memory={}", spec.memory),
            "--security-opt=no-new-privileges".into(),
        ]);
        arguments.extend(
            spec.labels
                .iter()
                .map(|(key, value)| format!("--label={key}={value}")),
        );
        arguments.extend(
            spec.volumes
                .iter()
                .map(|volume| format!("--volume={}:{}", volume.volume, volume.path)),
        );
        arguments.extend(spec.binds.iter().map(bind));
        arguments.push(format!("--workdir={}", spec.workdir.display()));
        arguments.extend(
            spec.env
                .iter()
                .map(|(name, value)| format!("--env={name}={value}")),
        );
        if let Some(cpus) = spec.cpus {
            arguments.push(format!("--cpus={cpus}"));
        }
        if let Some(pids) = spec.pids {
            arguments.push(format!("--pids-limit={pids}"));
        }
        self.user_namespace(&mut arguments);
        arguments.push(spec.image.clone());
        arguments
    }

    /// A throwaway container from `image`, removed after.
    #[allow(clippy::too_many_arguments)]
    pub fn run_once_arguments(
        &self,
        image: &str,
        entrypoint: &str,
        args: &[String],
        binds: &[Bind],
        volumes: &[vendetta_provision::Volume],
        network: bool,
        user: Option<&str>,
    ) -> Vec<String> {
        let mut arguments = strings(&["run", "--rm"]);
        if !network {
            arguments.push("--network=none".into());
        }
        arguments.extend(binds.iter().map(bind));
        arguments.extend(
            volumes
                .iter()
                .map(|volume| format!("--volume={}:{}", volume.volume, volume.path)),
        );
        self.user_namespace(&mut arguments);
        if let Some(user) = user {
            arguments.push(format!("--user={user}"));
        }
        arguments.extend(["--entrypoint".into(), entrypoint.into(), image.into()]);
        arguments.extend(args.iter().cloned());
        arguments
    }

    /// What Ctrl+P must reach: both runtimes take Ctrl+P Ctrl+Q to detach by default.
    fn detach_keys(&self) -> &'static str {
        match self.kind {
            Kind::Podman => "--detach-keys=",
            // Docker reads an empty value as its default; this one nobody types.
            Kind::Docker => "--detach-keys=ctrl-@,ctrl-@,ctrl-@,ctrl-@",
        }
    }

    /// A command inside: a binary-safe stdio pipe, or on a terminal with
    /// `terminal`'s variables.
    pub fn exec_arguments(
        &self,
        container: &str,
        user: Option<&str>,
        workdir: Option<&Path>,
        terminal: Option<&[(String, String)]>,
        command: &[String],
    ) -> Vec<String> {
        let mut arguments = strings(&["exec", "--interactive"]);
        if let Some(env) = terminal {
            arguments.extend(["--tty".into(), self.detach_keys().into()]);
            arguments.extend(
                env.iter()
                    .map(|(name, value)| format!("--env={name}={value}")),
            );
        }
        if let Some(user) = user {
            arguments.push(format!("--user={user}"));
        }
        if let Some(workdir) = workdir {
            arguments.push(format!("--workdir={}", workdir.display()));
        }
        arguments.push(container.into());
        arguments.extend(command.iter().cloned());
        arguments
    }
}

fn bind(bind: &Bind) -> String {
    format!(
        "--volume={}:{}{}",
        bind.source.display(),
        bind.path.display(),
        if bind.read_only { ":ro" } else { "" }
    )
}

/// Podman restarts sandboxes after a reboot only with this user's restart unit.
fn enable_restart(kind: Kind, person: bool) -> Result<()> {
    // A person's sandboxes are the admin's Podman's: `people add` enables it.
    if kind != Kind::Podman || person {
        return Ok(());
    }
    let systemctl = |arguments: &[&str]| {
        let mut command = Command::new("systemctl");
        command.args(arguments);
        bounded(command, Duration::from_secs(20))
    };
    let enabled = systemctl(&["--user", "is-enabled", "podman-restart.service"])
        .is_ok_and(|ran| ran.stdout.trim() == "enabled");
    if enabled {
        return Ok(());
    }
    let ran =
        systemctl(&["--user", "enable", "podman-restart.service"]).context("Run systemctl")?;
    if !ran.success() {
        bail!(
            "Enabling podman-restart.service failed: {}",
            ran.stderr.trim()
        );
    }
    Ok(())
}

/// `image inspect`'s lines of id, tags, and layers.
/// `stats`' lines, `NAME\tCPU%\tUSED / LIMIT`; Docker writes binary units,
/// Podman decimal ones, and either `--` for a figure it has not read.
fn parse_stats(text: &str) -> Vec<(String, vendetta_provision::Stats)> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let name = parts.next()?.trim().trim_start_matches('/').to_owned();
            let cpu = parts
                .next()?
                .trim()
                .strip_suffix('%')
                .and_then(|p| p.trim().parse::<f64>().ok())
                .map(|p| p / 100.0);
            let (used, limit) = parts.next()?.split_once('/')?;
            (!name.is_empty()).then(|| {
                (
                    name,
                    vendetta_provision::Stats {
                        cpu,
                        memory: vendetta_provision::size(used),
                        memory_limit: vendetta_provision::size(limit),
                        disk: None,
                    },
                )
            })
        })
        .collect()
}

/// `ps --size`'s lines, `NAME\tSIZE (virtual SIZE)`: the writable layer.
fn parse_sizes(text: &str) -> Vec<(String, u64)> {
    text.lines()
        .filter_map(|line| {
            let (name, size) = line.split_once('\t')?;
            let layer = size.split('(').next()?;
            Some((name.trim().to_owned(), vendetta_provision::size(layer)?))
        })
        .collect()
}

fn parse_images(text: &str) -> Vec<ImageEntry> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let id = fields.next()?.trim();
            let list = |field: Option<&str>| -> Vec<String> {
                field
                    .and_then(|field| {
                        serde_json::from_str::<Option<Vec<String>>>(field.trim()).ok()
                    })
                    .flatten()
                    .unwrap_or_default()
            };
            let tags = list(fields.next());
            let layers = list(fields.next());
            (!id.is_empty()).then(|| ImageEntry {
                id: id.to_owned(),
                tags,
                layers,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
