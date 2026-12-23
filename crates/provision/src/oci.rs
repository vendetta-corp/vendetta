//! Docker and rootless Podman as sandbox provisioners, through the subset of
//! their CLIs both share, on this host or over SSH (`crate::ssh`). Every
//! difference between Docker and Podman is in this file.

use crate::{
    ended::Ended,
    ssh::{self, Ssh},
};

use crate::{
    Argv, Bind, Call, Container, Description, Endpoint, ImageEntry, ImageInfo, ImageUser,
    Inspected, Provisioner, Ran, Request, Spec, Status, VolumeInfo, arch_name, bounded,
    find_on_path, host::NOT_SUPPORTED, strings,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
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

/// Arguments for a throwaway container run via [`Oci::run_once_arguments`].
pub struct RunOnceArgs<'a> {
    pub image: &'a str,
    pub entrypoint: &'a str,
    pub args: &'a [String],
    pub binds: &'a [Bind],
    pub volumes: &'a [crate::Volume],
    pub network: bool,
    /// As `--user` takes one; the image's own without.
    pub user: Option<&'a str>,
}

pub struct Oci {
    pub kind: Kind,
}

/// The runtime for one call.
pub struct Runtime {
    pub kind: Kind,
    pub program: PathBuf,
    /// The host it runs on, else this host.
    pub ssh: Option<Ssh>,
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
    crate::container_status(text)
}

/// What systemd sets in a service's processes, by which Podman keeps a
/// container's conmon in the calling service (see [`Runtime::own_scopes`]).
const SERVICE_MARK: &str = "INVOCATION_ID";

const INSPECT_FORMAT: &str =
    "{{.Name}}\t{{.Id}}\t{{.State.Status}}\t{{.State.Pid}}\t{{.Image}}\t{{json .Config.Labels}}";

/// How many other running containers are inspected to prove this runtime's
/// processes are this host's (see [`crate::mark_lost`]).
const PROOF_PEERS: usize = 4;

fn labels(text: &str) -> Option<BTreeMap<String, String>> {
    match serde_json::from_str::<Option<BTreeMap<String, String>>>(text.trim()) {
        Ok(labels) => Some(labels.unwrap_or_default()),
        Err(_) => None,
    }
}

/// One inspect line: the container's name (Docker writes it with a leading
/// slash), its id, what it is doing, and its process on the runtime's host.
fn parse_inspect(text: &str) -> Option<(String, Inspected)> {
    let mut fields = text.trim_end_matches('\n').splitn(6, '\t');
    let name = fields.next()?.trim_start_matches('/').to_owned();
    let id = fields.next()?.to_owned();
    let status = status(fields.next()?);
    let pid = fields.next()?.trim().parse().ok();
    let container = Container {
        status,
        image: fields.next()?.to_owned(),
        labels: labels(fields.next()?)?,
        lost: false,
    };
    Some((name, Inspected { container, id, pid }))
}

/// `ID\tPID` lines, each with a process.
fn parse_pids(text: &str) -> Vec<(String, u32)> {
    text.lines()
        .filter_map(|line| {
            let (id, pid) = line.trim().split_once('\t')?;
            Some((id.to_owned(), pid.parse().ok().filter(|pid| *pid > 0)?))
        })
        .collect()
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

/// Whether an `inspect` that failed only found nothing of the name: the
/// runtime says that, and no other failure. Over SSH, ssh's own lines (another
/// call has the shared connection) and the host's shell's (a locale it lacks)
/// come among the runtime's, and say nothing of the name.
fn all_missing(ran: &Ran) -> bool {
    // 255 is ssh's own, its connection lost: the rest of what the runtime said with it.
    let ended = (1..255).contains(&ran.code);
    let said = ran.stderr.to_ascii_lowercase();
    ended && said.lines().any(missing) && !said.lines().any(|line| failure(line) && !missing(line))
}

/// Named whole: a host with no runtime (`podman: not found`), a socket or a
/// store that is gone (`no such file`), are failures.
fn missing(line: &str) -> bool {
    [
        "no such container",
        "no such object",
        "no such volume",
        "no such image",
        "image not known",
    ]
    .iter()
    .any(|said| line.contains(said))
}

/// A line on which Docker or Podman says that something failed.
fn failure(line: &str) -> bool {
    let line = line.trim_start();
    [
        "error",
        "cannot connect to",
        "failed to ",
        "request returned",
        "docker:",
        "podman:",
    ]
    .iter()
    .any(|start| line.starts_with(start))
        || line.contains("permission denied while trying to connect")
        || ["error", "fatal", "panic"]
            .iter()
            .any(|level| line.contains(&format!(" level={level}")))
}

fn null() -> Value {
    Value::Null
}

/// The Dockerfile's stages that hold the image's programs; a build names the
/// context for each, so they are never compiled or cached as stages.
const BINARY_STAGES: [&str; 3] = ["binaries", "guest-binaries", "host-binaries"];

/// Gives each folder `$2`… to the user `$1` (`UID:GID`), unless all in it is
/// that user's.
const OWN: &str = r#"u=$1; shift
for d; do
  other=$(find "$d" ! -uid "${u%:*}" -print -quit) || exit 1
  [ -z "$other" ] || chown -hR "$u" "$d" || exit 1
done"#;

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
        if self.own_scopes() {
            command.env_remove(SERVICE_MARK);
        }
        command
    }

    /// Rootless Podman run from a systemd service (`INVOCATION_ID` set, as
    /// in a worker's unit) leaves each container's conmon in that service,
    /// so a stop or restart of the unit kills it and the container is left
    /// "running" with no process. Without the mark it gives each conmon a
    /// scope of its own, which outlives any unit.
    fn own_scopes(&self) -> bool {
        self.kind == Kind::Podman && self.ssh.is_none()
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
        let runtime = self.session_runtime();
        if runtime.is_some() || self.own_scopes() {
            command.push("/usr/bin/env".to_owned());
        }
        if self.own_scopes() {
            command.extend(["-u".to_owned(), SERVICE_MARK.to_owned()]);
        }
        if let Some(directory) = runtime {
            command.push(format!("XDG_RUNTIME_DIR={}", directory.display()));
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
            // A container that runs shows there is room for one.
            Request::Prepare { image, .. } => {
                let tried = self.run_once(
                    RunOnceArgs {
                        image: &image,
                        entrypoint: "/bin/sh",
                        args: &strings(&["-c", "exit 0"]),
                        binds: &[],
                        volumes: &[],
                        network: false,
                        user: None,
                    },
                    deadline,
                )?;
                unit(tried.checked("Trying the image"))?
            }
            Request::Create { spec } => {
                let end = Instant::now() + deadline;
                if self.ssh.is_some() {
                    self.own_volumes(&spec, deadline)?;
                }
                let left = end.saturating_duration_since(Instant::now());
                unit(self.checked(
                    &self.run_arguments(&spec, self.restarts(left)),
                    "Starting the container",
                    left,
                ))?
            }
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
            // Its volumes are folders on one disk: they have no size.
            Request::VolumeCreate { size: Some(_), .. } | Request::VolumeGrow { .. } => {
                bail!(
                    "{NOT_SUPPORTED}: {} gives volumes no size",
                    self.kind.program()
                )
            }
            Request::VolumeCreate { name, labels, .. } => {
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
                let id = self.inspected(
                    &strings(&["image", "inspect", "--format", "{{.Id}}", &reference]),
                    "Reading the image",
                    deadline,
                )?;
                json!(id.map(|id| ImageInfo {
                    id: id.trim().to_owned()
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
                ..
            } => json!(self.run_once(
                RunOnceArgs {
                    image: &image,
                    entrypoint: &entrypoint,
                    args: &args,
                    binds: &binds,
                    volumes: &volumes,
                    network,
                    // A VM image's own user is root, and it runs here too.
                    user: Some(&user.to_string()),
                },
                deadline
            )?),
            Request::Exec {
                name,
                user,
                workdir,
                command,
            } => {
                let ended = Ended::new();
                let command = ended.wrap(&command);
                let arguments =
                    self.exec_arguments(&name, user.as_deref(), workdir.as_deref(), None, &command);
                json!(ended.read(self.output(&arguments, deadline)?)?)
            }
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
            Request::PushCommand { reference } => {
                ensure!(
                    self.ssh.is_none(),
                    "An image is pushed from this host, with its login, never from another"
                );
                json!(Argv {
                    argv: self.argv(strings(&["push", &reference]), false)
                })
            }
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
                // Each command's pipe is as long as it runs, and passes all.
                long_lived: _,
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

    /// A throwaway run, its command's own end told from the runtime's.
    fn run_once(&self, run: RunOnceArgs<'_>, deadline: Duration) -> Result<Ran> {
        let ended = Ended::new();
        let mut command = vec![run.entrypoint.to_owned()];
        command.extend(run.args.iter().cloned());
        let command = ended.wrap(&command);
        let arguments = self.run_once_arguments(RunOnceArgs {
            entrypoint: &command[0],
            args: &command[1..],
            ..run
        });
        ended.read(self.output(&arguments, deadline)?)
    }

    /// Gives a sandbox's volumes to the image's user before its container is
    /// made, as its entrypoint writes to them: a host's sandbox runs in the
    /// runtime's own user mapping, so a new volume's folder is root's, and
    /// what an earlier container wrote in another mapping (Podman's keep-id)
    /// is some other user's. Done as root in a throwaway run.
    fn own_volumes(&self, spec: &Spec, deadline: Duration) -> Result<()> {
        if spec.volumes.is_empty() {
            return Ok(());
        }
        let mut args = strings(&["-c", OWN, "sh", &spec.user.to_string()]);
        args.extend(spec.volumes.iter().map(|volume| volume.path.clone()));
        self.run_once(
            RunOnceArgs {
                image: &spec.image,
                entrypoint: "/bin/sh",
                args: &args,
                binds: &[],
                volumes: &spec.volumes,
                network: false,
                user: Some("root"),
            },
            deadline,
        )?
        .checked("Giving the sandbox's volumes to the image's user")
        .map(drop)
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
        let (names_found, mut inspected): (Vec<String>, Vec<Inspected>) = output
            .stdout
            .lines()
            .filter_map(parse_inspect)
            .filter(|(name, _)| names.contains(name))
            .unzip();
        // Over SSH its process is on that host: the runtime's word stands.
        if self.ssh.is_none() {
            crate::mark_lost(&mut inspected, || self.running_pids(deadline));
        }
        let found: HashMap<String, Container> = names_found
            .into_iter()
            .zip(inspected.into_iter().map(|one| one.container))
            .collect();
        // Missing containers are not a failure; anything else is.
        ensure!(
            output.success() || all_missing(&output),
            "{} inspect failed: {}",
            self.kind.program(),
            output.stderr.trim()
        );
        Ok(found)
    }

    /// One `inspect`'s output, or `None` when the runtime says there is no
    /// such thing: its own failure is an error, never "none".
    fn inspected(
        &self,
        arguments: &[String],
        what: &str,
        deadline: Duration,
    ) -> Result<Option<String>> {
        let output = self.output(arguments, deadline)?;
        if all_missing(&output) {
            return Ok(None);
        }
        output.checked(what).map(Some)
    }

    /// A few running containers' ids and processes, to prove this runtime's
    /// processes this host's; none when the runtime cannot say.
    fn running_pids(&self, deadline: Duration) -> Vec<(String, u32)> {
        let listed = self.output(
            &strings(&[
                "container",
                "ps",
                "--no-trunc",
                "-q",
                "--filter",
                "status=running",
            ]),
            deadline,
        );
        let Ok(listed) = listed else {
            return Vec::new();
        };
        let mut arguments = strings(&[
            "container",
            "inspect",
            "--format",
            "{{.Id}}\t{{.State.Pid}}",
        ]);
        arguments.extend(
            listed
                .stdout
                .split_whitespace()
                .take(PROOF_PEERS)
                .map(str::to_owned),
        );
        if arguments.len() == 4 {
            return Vec::new();
        }
        self.output(&arguments, deadline)
            .map(|output| parse_pids(&output.stdout))
            .unwrap_or_default()
    }

    /// Each running container's CPU and memory, and the writable layer of
    /// each sized one: `stats` takes about a second, as the runtime samples
    /// CPU twice; `ps --size` walks each layer, so the core asks rarely.
    fn stats(
        &self,
        running: &[String],
        sized: &[String],
        deadline: Duration,
    ) -> Result<BTreeMap<String, crate::Stats>> {
        let mut found: BTreeMap<String, crate::Stats> = BTreeMap::new();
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
        let Some(text) = self.inspected(
            &strings(&["volume", "inspect", "--format", "{{json .Labels}}", volume]),
            "Reading a volume",
            deadline,
        )?
        else {
            return Ok(None);
        };
        let labels = labels(&text).context("Unexpected volume inspect output")?;
        // `create` gives them to the image's user, whoever that is now.
        Ok(Some(VolumeInfo { labels, user: None }))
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

    /// Whether this runtime may bring a sandbox whose process died back by
    /// itself. Podman before 5 wedges such a container (its cleanup holds the
    /// container's lock for good), so there it stays stopped until `people update`
    /// or the worker starts it.
    fn restarts(&self, deadline: Duration) -> bool {
        self.kind == Kind::Docker
            || self
                .checked(
                    &strings(&["version", "--format", "{{.Client.Version}}"]),
                    "Reading the runtime's version",
                    deadline,
                )
                .ok()
                .is_none_or(|version| podman_restarts(&version))
    }

    /// `run -d` for a sandbox's container: no ports, no extra networks.
    /// `restarts`: whether the runtime brings it back when its process dies.
    pub fn run_arguments(&self, spec: &Spec, restarts: bool) -> Vec<String> {
        let mut arguments = strings(&["run", "--detach", "--init"]);
        arguments.extend([
            format!("--name={}", spec.name),
            format!("--hostname={}", spec.name),
            // Podman's restart unit starts only `always` at boot; while it
            // runs, Podman treats both alike, and a stop stays a stop.
            match (self.kind, restarts) {
                (_, false) => "--restart=no",
                (Kind::Docker, true) => "--restart=unless-stopped",
                (Kind::Podman, true) => "--restart=always",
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
    pub fn run_once_arguments(&self, run: RunOnceArgs<'_>) -> Vec<String> {
        let RunOnceArgs {
            image,
            entrypoint,
            args,
            binds,
            volumes,
            network,
            user,
        } = run;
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

/// Whether a Podman of this `version` (`4.9.3`) brings a container whose
/// process died back without wedging it: 5 and later. One it cannot read does.
fn podman_restarts(version: &str) -> bool {
    version
        .trim()
        .split('.')
        .next()
        .and_then(|major| major.parse::<u32>().ok())
        .is_none_or(|major| major >= 5)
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

/// `stats`' lines, `NAME\tCPU%\tUSED / LIMIT`; Docker writes binary units,
/// Podman decimal ones, and either `--` for a figure it has not read.
fn parse_stats(text: &str) -> Vec<(String, crate::Stats)> {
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
                    crate::Stats {
                        cpu,
                        memory: crate::size(used),
                        memory_limit: crate::size(limit),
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
            Some((name.trim().to_owned(), crate::size(layer)?))
        })
        .collect()
}

/// `image inspect`'s lines of id, tags, and layers.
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
