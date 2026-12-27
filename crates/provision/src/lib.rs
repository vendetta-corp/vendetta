//! Sandbox provisioners: what makes a sandbox, in neutral terms
//! (docs/plugins.md, "Writing a provisioner"). A provisioner is a program the
//! core runs once per call (`vendetta-provision-NAME call REQUEST`), never a
//! supervised process: [`Driver`] is the core's side, [`run`] a provisioner's
//! `main`. Each call is bounded by its deadline, ended with all it started past
//! it, and what the provisioner runs for it shares that one deadline and ends
//! with the provisioner; nothing retries. [`host`] is the host contract the same programs
//! may answer as `host REQUEST`. Shared OCI runtime (`oci`) and SSH (`ssh`)
//! helpers live here for provisioner binaries and VM backends.

pub mod ended;
pub mod host;
pub mod oci;
pub mod ssh;
pub mod vm_settings;

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io::Read,
    ops::DerefMut,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};
use vendetta_protocol_rt::child::{LastingChild, OwnedChild, exited, until};

#[cfg(feature = "test-hooks")]
/// A provisioner a test runs in its own process, found by [`Driver::find`]
/// before any program: each call is a function call, and the reporter's
/// command a stream.
pub trait InProcess: Provisioner + Send + Sync {
    /// The process an `ExecCommand` would start, its stdin and stdout one stream.
    fn stream(&self, request: Request) -> Result<std::os::unix::net::UnixStream>;
}

/// The in-process provisioners: installed by tests, never removed.
#[cfg(feature = "test-hooks")]
static IN_PROCESS: std::sync::Mutex<BTreeMap<String, std::sync::Arc<dyn InProcess>>> =
    std::sync::Mutex::new(BTreeMap::new());

/// What [`Driver::path`] is for an in-process provisioner: no program's.
#[cfg(feature = "test-hooks")]
const IN_PROCESS_PREFIX: &str = "in-process:";

/// Makes `provisioner` runtime `name`'s in this process.
#[cfg(feature = "test-hooks")]
pub fn install(name: &str, provisioner: std::sync::Arc<dyn InProcess>) {
    IN_PROCESS
        .lock()
        .unwrap()
        .insert(name.to_owned(), provisioner);
}

/// A provisioner's program for runtime `name`.
pub fn program_name(name: &str) -> String {
    format!("{PROGRAM_PREFIX}{name}")
}

const PROGRAM_PREFIX: &str = "vendetta-provision-";

/// What a container is doing, normalized across provisioners.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Running,
    Stopped,
    /// Starting, restarting, paused, or removing: not usable yet.
    Busy,
}

/// A container's state as its runtime words it (`State.Status`).
pub fn container_status(text: &str) -> Status {
    match text {
        "running" => Status::Running,
        "created" | "exited" | "stopped" | "configured" | "dead" => Status::Stopped,
        _ => Status::Busy,
    }
}

/// One container as its runtime inspected it: what it reports, and the
/// runtime's id and process for it (`State.Pid`, 0 or none when it has none).
#[derive(Clone, Debug)]
pub struct Inspected {
    pub container: Container,
    pub id: String,
    pub pid: Option<u32>,
}

/// Marks lost each container its runtime calls running whose process this
/// host proves gone, as when the runtime lost it with its monitor: its pid
/// runs here no longer, and this runtime's processes are proven to be this
/// host's, by a running container whose process's cgroup here names it (one
/// of `inspected`, else one of `others()`: running containers' ids and pids,
/// asked only then). Unproven, as for a runtime on another host or in a VM,
/// the runtime's word stands: a missing pid there is no one's here.
pub fn mark_lost(inspected: &mut [Inspected], others: impl FnOnce() -> Vec<(String, u32)>) {
    mark_lost_in(inspected, others, Path::new("/proc"))
}

fn mark_lost_in(
    inspected: &mut [Inspected],
    others: impl FnOnce() -> Vec<(String, u32)>,
    proc: &Path,
) {
    if !proc.join("self").exists() {
        return;
    }
    let missing = |one: &Inspected| {
        one.container.status == Status::Running
            && one
                .pid
                .is_some_and(|pid| pid > 0 && !proc.join(pid.to_string()).exists())
    };
    if !inspected.iter().any(missing) {
        return;
    }
    let here = |id: &str, pid: u32| runs_here_in(pid, id, proc);
    let proven = inspected.iter().any(|one| {
        one.container.status == Status::Running && one.pid.is_some_and(|pid| here(&one.id, pid))
    }) || others().iter().any(|(id, pid)| here(id, *pid));
    if !proven {
        return;
    }
    for one in inspected.iter_mut() {
        if missing(one) {
            one.container.status = Status::Stopped;
            one.container.lost = true;
        }
    }
}

/// Whether process `pid` here is container `id`'s: its cgroup names the
/// container's full id, as Docker's and Podman's scopes do.
fn runs_here_in(pid: u32, id: &str, proc: &Path) -> bool {
    id.len() >= 32
        && id.bytes().all(|byte| byte.is_ascii_hexdigit())
        && std::fs::read_to_string(proc.join(pid.to_string()).join("cgroup"))
            .is_ok_and(|cgroup| cgroup.contains(id))
}

#[cfg(test)]
mod live_tests {
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const PEER: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    fn running(id: &str, pid: u32) -> Inspected {
        Inspected {
            container: Container {
                status: Status::Running,
                image: String::new(),
                labels: BTreeMap::new(),
                lost: false,
            },
            id: id.to_owned(),
            pid: Some(pid),
        }
    }

    fn process(proc: &Path, pid: u32, cgroup: &str) {
        let dir = proc.join(pid.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cgroup"), cgroup).unwrap();
    }

    /// A running container whose process is gone is lost only once this
    /// host proves the runtime's processes its own; a runtime on another
    /// host or in a VM, whose pids mean nothing here, keeps its word.
    #[test]
    fn a_missing_process_is_lost_only_when_the_runtime_is_proven_here() {
        let proc = tempfile::tempdir().unwrap();
        let proc = proc.path();
        std::fs::create_dir(proc.join("self")).unwrap();
        let status = |mut list: Vec<Inspected>, others: Vec<(String, u32)>| {
            mark_lost_in(&mut list, || others, proc);
            list.into_iter()
                .map(|one| (one.container.status, one.container.lost))
                .collect::<Vec<_>>()
        };
        let lost = (Status::Stopped, true);
        let kept = (Status::Running, false);
        // Nothing proves the runtime here: a remote daemon's or a VM's.
        assert_eq!(status(vec![running(ID, 43)], vec![]), [kept]);
        // A pid here that is some other process proves nothing either.
        process(
            proc,
            44,
            "0::/user.slice/session-1.scope
",
        );
        assert_eq!(
            status(vec![running(ID, 43)], vec![(PEER.into(), 44)]),
            [kept]
        );
        // A running peer whose process here is its container's proves it.
        process(
            proc,
            45,
            &format!(
                "0::/system.slice/docker-{PEER}.scope
"
            ),
        );
        assert_eq!(
            status(vec![running(ID, 43)], vec![(PEER.into(), 45)]),
            [lost]
        );
        assert_eq!(
            status(vec![running(ID, 43), running(PEER, 45)], vec![]),
            [lost, kept]
        );
        // Its own process still here, or none to judge: running.
        assert_eq!(status(vec![running(PEER, 45)], vec![]), [kept]);
        assert_eq!(
            status(vec![running(ID, 0)], vec![(PEER.into(), 45)]),
            [kept]
        );
        let mut stopped = running(ID, 43);
        stopped.container.status = Status::Stopped;
        assert_eq!(
            status(vec![stopped], vec![(PEER.into(), 45)]),
            [(Status::Stopped, false)]
        );
        // No /proc here: the runtime's word stands.
        let elsewhere = tempfile::tempdir().unwrap();
        let mut list = vec![running(ID, 43)];
        mark_lost_in(&mut list, || vec![(PEER.into(), 45)], elsewhere.path());
        assert_eq!(list[0].container.status, Status::Running);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Container {
    pub status: Status,
    pub image: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// Its runtime calls it running, but this host proved its process gone
    /// ([`mark_lost`]); `status` reads stopped. Only such a container is
    /// stopped to settle its runtime's record without its owner's `--stop`.
    #[serde(default)]
    pub lost: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Volume {
    pub volume: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bind {
    pub source: PathBuf,
    pub path: PathBuf,
    pub read_only: bool,
}

/// A sandbox's container: what `create` makes and starts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spec {
    /// The container's name and hostname.
    pub name: String,
    pub image: String,
    pub labels: Vec<(String, String)>,
    pub memory: String,
    pub cpus: Option<f64>,
    pub pids: Option<u32>,
    pub volumes: Vec<Volume>,
    pub binds: Vec<Bind>,
    pub env: Vec<(String, String)>,
    pub workdir: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Terminal {
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "method",
    content = "params",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Request {
    Setup {
        person: bool,
    },
    ImageUser,
    /// What the sandboxes it makes run: their OS and architecture.
    Describe,
    Containers {
        names: Vec<String>,
    },
    /// Makes what `create` needs that no container is part of, and looks
    /// whether there is room for the container `name` once an earlier one of
    /// that name is gone, so `create` does not fail for want of either then.
    Prepare {
        image: String,
        name: String,
    },
    Create {
        spec: Spec,
    },
    Start {
        name: String,
    },
    Stop {
        name: String,
    },
    Remove {
        name: String,
        force: bool,
    },
    VolumeCreate {
        name: String,
        labels: Vec<(String, String)>,
    },
    Volume {
        name: String,
    },
    VolumeRemove {
        name: String,
    },
    Image {
        reference: String,
    },
    ImageLabel {
        reference: String,
        label: String,
    },
    ImageTag {
        source: String,
        target: String,
    },
    ImageRemove {
        reference: String,
    },
    /// Every image the runtime holds: its id, tags, and layers.
    Images,
    RunOnce {
        image: String,
        entrypoint: String,
        args: Vec<String>,
        binds: Vec<Bind>,
        /// Volumes a sandbox has, such as a host's clone, read in a throwaway run.
        #[serde(default)]
        volumes: Vec<Volume>,
        network: bool,
        /// The image's user unless named: `root` to give volumes back to it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user: Option<String>,
    },
    Exec {
        name: String,
        /// The image's user unless named: `root` for what agents must not change.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user: Option<String>,
        workdir: Option<PathBuf>,
        command: Vec<String>,
    },
    BuildCommand {
        tag: String,
        context: PathBuf,
        args: Vec<(String, String)>,
    },
    PullCommand {
        reference: String,
    },
    /// An image as a tar stream on stdout, for another runtime's `load_command`.
    SaveCommand {
        reference: String,
    },
    /// Loads the image tar stream read on stdin.
    LoadCommand,
    ExecCommand {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user: Option<String>,
        workdir: Option<PathBuf>,
        command: Vec<String>,
        terminal: Option<Terminal>,
    },
    /// The runtime's Engine API socket on this host, through which the
    /// core runs the link's command itself (docs/plugins.md).
    Endpoint,
    /// `{NAME: Stats}`: CPU and memory of each of `running`, and the
    /// writable layer's size of each of `sized`; a name it cannot read is
    /// left out.
    Stats {
        running: Vec<String>,
        #[serde(default)]
        sized: Vec<String>,
    },
}

/// A container's figures: `cpu` in cores busy (1.5 is one and a half),
/// `memory` and its `memory_limit` in bytes (the runtime's, which is the
/// host's without one), `disk` its writable layer in bytes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<u64>,
}

/// A size as Docker and Podman print one: `1.2GiB`, `12.3MB`, `512kB`, `0B`.
pub fn size(text: &str) -> Option<u64> {
    let text = text.trim();
    let split = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let number: f64 = number.parse().ok()?;
    let scale: f64 = match unit.trim().to_ascii_lowercase().as_str() {
        "" | "b" => 1.0,
        "kb" => 1e3,
        "mb" => 1e6,
        "gb" => 1e9,
        "tb" => 1e12,
        "kib" => 1024.0,
        "mib" => 1024.0 * 1024.0,
        "gib" => 1024.0 * 1024.0 * 1024.0,
        "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((number * scale).round() as u64)
}

impl Request {
    pub fn method(&self) -> &'static str {
        match self {
            Self::Setup { .. } => "setup",
            Self::ImageUser => "image_user",
            Self::Describe => "describe",
            Self::Containers { .. } => "containers",
            Self::Prepare { .. } => "prepare",
            Self::Create { .. } => "create",
            Self::Start { .. } => "start",
            Self::Stop { .. } => "stop",
            Self::Remove { .. } => "remove",
            Self::VolumeCreate { .. } => "volume_create",
            Self::Volume { .. } => "volume",
            Self::VolumeRemove { .. } => "volume_remove",
            Self::Image { .. } => "image",
            Self::ImageLabel { .. } => "image_label",
            Self::ImageTag { .. } => "image_tag",
            Self::ImageRemove { .. } => "image_remove",
            Self::Images => "images",
            Self::RunOnce { .. } => "run_once",
            Self::Exec { .. } => "exec",
            Self::BuildCommand { .. } => "build_command",
            Self::PullCommand { .. } => "pull_command",
            Self::SaveCommand { .. } => "save_command",
            Self::LoadCommand => "load_command",
            Self::ExecCommand { .. } => "exec_command",
            Self::Endpoint => "endpoint",
            Self::Stats { .. } => "stats",
        }
    }
}

/// One call: the request, the runtime's own program when configured, and how
/// long the provisioner has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    #[serde(flatten)]
    pub request: Request,
    pub program: Option<PathBuf>,
    /// The provisioner's own settings: a host's `[hosts.NAME]` table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<Value>,
    pub deadline_ms: u64,
}

impl Call {
    pub fn deadline(&self) -> Duration {
        Duration::from_millis(self.deadline_ms)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageUser {
    pub uid: u32,
    pub gid: u32,
}

/// What a provisioner's sandboxes run, in Go's names (`linux`, `amd64`, `arm64`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Description {
    pub os: String,
    pub arch: String,
    /// It mounts nothing of this host's (`spec.binds` must be empty): the
    /// core copies in what it would bind, as for an SSH host's sandbox,
    /// while the image stays this host's. VM runtimes.
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_binds: bool,
    /// A VM runtime's: whether it can run VMs here now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vm: Option<VmSupport>,
}

fn is_false(flag: &bool) -> bool {
    !*flag
}

/// Whether VMs run here: `/dev/kvm` writable, the VMM and its helpers
/// found; `reason` says what is missing when not.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmSupport {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// An architecture in Go's names, as either runtime or `uname -m` writes it.
pub fn arch_name(arch: &str) -> String {
    match arch.trim() {
        "x86_64" | "x86-64" | "amd64" => "amd64",
        "aarch64" | "arm64" => "arm64",
        "armv7l" | "armhf" | "arm" => "arm",
        other => return other.to_ascii_lowercase(),
    }
    .to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeInfo {
    pub labels: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageInfo {
    pub id: String,
}

/// One image a runtime holds, as `images` lists it: its layers' uncompressed
/// digests (`sha256:…`), bottom first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageEntry {
    pub id: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub layers: Vec<String>,
}

/// What a command printed and how it ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ran {
    /// The exit code, or `-1` for a signal.
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Ran {
    pub fn success(&self) -> bool {
        self.code == 0
    }

    /// Its stdout, or an error naming `what` and its last line of stderr.
    pub fn checked(self, what: &str) -> Result<String> {
        ensure!(
            self.success(),
            "{what} failed: {}",
            self.stderr
                .trim()
                .lines()
                .last()
                .unwrap_or("no error output")
        );
        Ok(self.stdout)
    }
}

/// The Engine API socket a local runtime answers on: none for a remote host
/// or a runtime that serves none, whose link is `exec_command`'s argv.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub socket: Option<PathBuf>,
}

/// An argv the core runs itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Argv {
    pub argv: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Answer {
    Ok(Value),
    Error(String),
}

/// The largest answer the core reads.
const MAX_ANSWER: u64 = 16 << 20;
/// Time a provisioner has past its deadline to say it ran out.
const GRACE: Duration = Duration::from_secs(5);
/// The part of [`GRACE`] in which it may undo what it had begun.
const UNDOING: Duration = Duration::from_secs(4);
/// The longest what a failed command started has to pass on its last words.
const LAST_WORDS: Duration = Duration::from_secs(1);

/// When the request this process answers must be done: set in a provisioner,
/// which answers one and exits, never in the core.
static REQUEST_ENDS: OnceLock<Instant> = OnceLock::new();

/// What a call that may take `most` has of the time until `ends`; one made after
/// that, to undo what was begun, has what is left of [`UNDOING`].
fn left(most: Duration, ends: Instant, now: Instant) -> Duration {
    let ends = if now < ends { ends } else { ends + UNDOING };
    most.min(ends.saturating_duration_since(now))
}

/// A provisioner as the core calls it.
#[derive(Clone, Debug)]
pub struct Driver {
    /// The provisioner's runtime name, `docker` for `vendetta-provision-docker`.
    pub name: String,
    /// The provisioner's own program.
    pub path: PathBuf,
    /// The runtime's program, passed on in each call.
    pub program: Option<PathBuf>,
    /// Variables set (`Some`) or removed (`None`) on everything the driver runs.
    pub env: Vec<(OsString, Option<OsString>)>,
    /// Passed on in each call: a host's settings.
    pub settings: Option<Value>,
}

impl Driver {
    /// The provisioner `name`, beside `beside` (the core's own executable's
    /// folder) or on `PATH`.
    pub fn find(name: &str, beside: Option<&Path>, program: Option<PathBuf>) -> Result<Self> {
        #[cfg(feature = "test-hooks")]
        if IN_PROCESS.lock().unwrap().contains_key(name) {
            return Ok(Self {
                name: name.to_owned(),
                path: format!("{IN_PROCESS_PREFIX}{name}").into(),
                program,
                env: Vec::new(),
                settings: None,
            });
        }
        let file = program_name(name);
        let path = beside
            .map(|folder| folder.join(&file))
            .filter(|path| executable(path))
            .or_else(|| find_on_path(&file))
            .with_context(|| format!("No provisioner {name}: {file} is not installed"))?;
        Ok(Self {
            name: name.to_owned(),
            path,
            program,
            env: Vec::new(),
            settings: None,
        })
    }

    /// The in-process provisioner this driver runs, if it is one.
    #[cfg(feature = "test-hooks")]
    fn in_process(&self) -> Option<std::sync::Arc<dyn InProcess>> {
        let name = self.path.to_str()?.strip_prefix(IN_PROCESS_PREFIX)?;
        IN_PROCESS.lock().unwrap().get(name).cloned()
    }

    /// An `ExecCommand`'s process as one stream, from an in-process
    /// provisioner; `None` from a program, whose command the caller runs.
    #[cfg(feature = "test-hooks")]
    pub fn stream(&self, request: Request) -> Option<Result<std::os::unix::net::UnixStream>> {
        Some(self.in_process()?.stream(request))
    }

    /// `command`, with this driver's environment.
    pub fn prepare(&self, mut command: Command) -> Command {
        for (name, value) in &self.env {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        command
    }

    /// Runs one call and reads its answer.
    pub fn call<T: DeserializeOwned>(&self, request: Request, deadline: Duration) -> Result<T> {
        let method = request.method();
        let call = Call {
            request,
            program: self.program.clone(),
            settings: self.settings.clone(),
            deadline_ms: deadline_ms(deadline),
        };
        #[cfg(feature = "test-hooks")]
        if let Some(provisioner) = self.in_process() {
            return provisioner.call(call).and_then(|value| {
                serde_json::from_value(value)
                    .with_context(|| format!("{} {method}: unexpected answer", self.name))
            });
        }
        self.invoke("call", serde_json::to_string(&call)?, method, deadline)
    }

    /// Runs one host call and reads its answer. The request goes on the
    /// provisioner's stdin (`host -`), never its argv, which any local user
    /// reads in `/proc`: a `create` carries an enrollment code.
    pub fn host<T: DeserializeOwned>(
        &self,
        request: host::HostRequest,
        deadline: Duration,
    ) -> Result<T> {
        let method = request.method();
        let call = host::HostCall {
            request,
            settings: self.settings.clone(),
            deadline_ms: deadline_ms(deadline),
        };
        #[cfg(feature = "test-hooks")]
        if let Some(provisioner) = self.in_process() {
            return provisioner.host(call).and_then(|value| {
                serde_json::from_value(value)
                    .with_context(|| format!("{} {method}: unexpected answer", self.name))
            });
        }
        let mut command = vendetta_instance::command(&self.path);
        command.arg("host").arg(STDIN);
        let input = serde_json::to_vec(&call)?;
        self.answer(command, Some(input), method, deadline)
    }

    fn invoke<T: DeserializeOwned>(
        &self,
        verb: &str,
        request: String,
        method: &str,
        deadline: Duration,
    ) -> Result<T> {
        let mut command = vendetta_instance::command(&self.path);
        command.arg(verb).arg(request);
        self.answer(command, None, method, deadline)
    }

    fn answer<T: DeserializeOwned>(
        &self,
        command: Command,
        input: Option<Vec<u8>>,
        method: &str,
        deadline: Duration,
    ) -> Result<T> {
        let command = self.prepare(command);
        // Its stderr is the caller's: what it says reaches the log or terminal.
        let ran = bounded_input(command, input, deadline + GRACE, false, MAX_ANSWER)
            .with_context(|| format!("{} {method}", self.name))?;
        let answer: Answer = serde_json::from_str(ran.stdout.trim()).with_context(|| {
            format!("{} {method} gave no answer (exit {})", self.name, ran.code)
        })?;
        match answer {
            Answer::Ok(value) => serde_json::from_value(value)
                .with_context(|| format!("{} {method}: unexpected answer", self.name)),
            Answer::Error(error) => Err(anyhow!(error)),
        }
    }

    /// An argv the provisioner gives, as a command with this driver's environment.
    pub fn command(&self, request: Request, deadline: Duration) -> Result<Command> {
        let Argv { argv } = self.call(request, deadline)?;
        let (program, arguments) = argv.split_first().context("An empty command")?;
        let mut command = vendetta_instance::command(program);
        command.args(arguments);
        Ok(self.prepare(command))
    }

    /// An argv the provisioner gives, whole, for a host terminal to run.
    pub fn argv(&self, request: Request, deadline: Duration) -> Result<Vec<String>> {
        let Argv { argv } = self.call(request, deadline)?;
        ensure!(!argv.is_empty(), "An empty command");
        Ok(argv)
    }
}

fn deadline_ms(deadline: Duration) -> u64 {
    deadline.as_millis().try_into().unwrap_or(u64::MAX)
}

/// What a provisioner does: one call, its answer as JSON.
pub trait Provisioner {
    fn call(&self, call: Call) -> Result<Value>;

    /// One host call; a provisioner that makes no hosts refuses it.
    fn host(&self, call: host::HostCall) -> Result<Value> {
        bail!(
            "{}: {} makes no hosts",
            host::NOT_SUPPORTED,
            call.request.method()
        )
    }
}

/// The request argument that says the request is on stdin.
pub const STDIN: &str = "-";

/// The most of a request read from stdin.
const MAX_REQUEST: u64 = 1 << 20;

/// A request as given: the argument, or stdin when it is [`STDIN`].
fn request_text(argument: &str) -> Result<String> {
    if argument != STDIN {
        return Ok(argument.to_owned());
    }
    let mut text = String::new();
    std::io::stdin()
        .take(MAX_REQUEST)
        .read_to_string(&mut text)
        .context("Read the request")?;
    Ok(text)
}

/// A provisioner's `main`: `call REQUEST` answers one call on stdout, and
/// `host REQUEST` one host call; a REQUEST of `-` is read from stdin, as
/// the core sends every host call.
pub fn run(provisioner: &impl Provisioner) -> ! {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let answer = match arguments.as_slice() {
        [verb, request] if verb == "call" => request_text(request).and_then(|request| {
            let call: Call = serde_json::from_str(&request).context("A malformed call")?;
            let _ = REQUEST_ENDS.set(Instant::now() + call.deadline());
            provisioner.call(call)
        }),
        [verb, request] if verb == "host" => request_text(request).and_then(|request| {
            let call: host::HostCall =
                serde_json::from_str(&request).context("A malformed host call")?;
            let _ = REQUEST_ENDS.set(Instant::now() + call.deadline());
            provisioner.host(call)
        }),
        _ => {
            eprintln!("Usage: {} call|host REQUEST", program_name("NAME"));
            std::process::exit(2);
        }
    };
    let (answer, code) = match answer {
        Ok(value) => (Answer::Ok(value), 0),
        Err(error) => (Answer::Error(format!("{error:#}")), 1),
    };
    println!(
        "{}",
        serde_json::to_string(&answer).unwrap_or_else(|_| r#"{"error":"unserializable"}"#.into())
    );
    std::process::exit(code);
}

/// Runs `command` with no input, ending it with all it started past `deadline`;
/// its output is bounded too. In a provisioner it ends with the request's own
/// deadline as well, and with the provisioner, however that ends: nobody is left
/// to read its answer. In the core it goes on, so that a restart leaves no
/// sandbox half made.
pub fn bounded(command: Command, deadline: Duration) -> Result<Ran> {
    bounded_input(command, None, deadline, true, MAX_ANSWER)
}

/// [`bounded`], all of its stdout kept: a listing that may run past
/// [`bounded`]'s cap.
pub fn bounded_whole(command: Command, deadline: Duration) -> Result<Ran> {
    bounded_input(command, None, deadline, true, u64::MAX)
}

/// [`bounded`], given `input` on its stdin: what no command line may hold.
pub fn bounded_given(command: Command, input: Vec<u8>, deadline: Duration) -> Result<Ran> {
    bounded_input(command, Some(input), deadline, true, MAX_ANSWER)
}

/// Runs `command`, `input` written to its stdin and closed, ending it with all
/// it started past `deadline`; at most `max_stdout` of its stdout kept.
fn bounded_input(
    mut command: Command,
    input: Option<Vec<u8>>,
    deadline: Duration,
    capture_err: bool,
    max_stdout: u64,
) -> Result<Ran> {
    command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(if capture_err {
            Stdio::piped()
        } else {
            Stdio::inherit()
        })
        // Out of a terminal's reach: a Ctrl+C would leave a sandbox half made.
        .process_group(0);
    let named = format!("Run {}", command.get_program().to_string_lossy());
    match REQUEST_ENDS.get() {
        Some(&ends) => {
            let deadline = left(deadline, ends, Instant::now());
            let child = OwnedChild::spawn(&mut command).context(named)?;
            answered(child, OwnedChild::wait_until, input, deadline, max_stdout)
        }
        None => {
            let child = LastingChild::spawn(&mut command).context(named)?;
            answered(child, LastingChild::wait_until, input, deadline, max_stdout)
        }
    }
}

/// What `child` printed and how it ended, `wait` waiting for it; past
/// `deadline` it is dropped, and so ended.
fn answered<C: DerefMut<Target = Child>>(
    mut child: C,
    wait: fn(&mut C, Instant) -> std::io::Result<Option<ExitStatus>>,
    input: Option<Vec<u8>>,
    deadline: Duration,
    max_stdout: u64,
) -> Result<Ran> {
    let writer = match (input, child.stdin.take()) {
        (Some(input), Some(mut stdin)) => Some(vendetta_instance::spawn(move || {
            use std::io::Write;
            // A provisioner that reads none of it ends the write; its answer says why.
            let _ = stdin.write_all(&input);
        })),
        _ => None,
    };
    let mut stdout = child.stdout.take().context("No stdout")?;
    let out = vendetta_instance::spawn(move || {
        let mut text = Vec::new();
        let _ = (&mut stdout).take(max_stdout).read_to_end(&mut text);
        text
    });
    let err = child
        .stderr
        .take()
        .map(|mut stderr| vendetta_instance::spawn(move || tail(&mut stderr, 1 << 20)));
    let ends = Instant::now() + deadline;
    if until(ends, || exited(&child))? == Some(false) {
        // Waited for, an `OwnedChild` that failed ends its group, and with it a helper
        // its words go through, as a wrapper's `tee`: those are read first.
        let read = || out.is_finished() && err.as_ref().is_none_or(|err| err.is_finished());
        let most = ends.min(Instant::now() + LAST_WORDS);
        until(most, || Ok(read().then_some(())))?;
    }
    let Some(status) = wait(&mut child, ends)? else {
        drop(child);
        bail!(
            "timed out after {:.0} s{}",
            deadline.as_secs_f64(),
            ended_with(out, err)
        );
    };
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    Ok(Ran {
        code: code(status),
        stdout: String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned(),
        stderr: err
            .map(|err| String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned())
            .unwrap_or_default(),
    })
}

/// All of `from` read, its last `most` bytes kept: an error's own words come last.
pub fn tail(from: &mut impl Read, most: usize) -> Vec<u8> {
    let mut text = Vec::new();
    let mut chunk = vec![0; 64 << 10];
    loop {
        match from.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => text.extend_from_slice(&chunk[..read]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
        if text.len() > 2 * most {
            text.drain(..text.len() - most);
        }
    }
    text.drain(..text.len().saturating_sub(most));
    text
}

/// The end of what a command killed past its deadline printed: its readers
/// finish once all that descends from it is gone, unless a daemon it left
/// still holds a pipe, when what it printed is left unread.
fn ended_with(
    out: std::thread::JoinHandle<Vec<u8>>,
    err: Option<std::thread::JoinHandle<Vec<u8>>>,
) -> String {
    let until = Instant::now() + Duration::from_secs(1);
    let read = |reader: std::thread::JoinHandle<Vec<u8>>| {
        while !reader.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        if reader.is_finished() {
            reader.join().unwrap_or_default()
        } else {
            Vec::new()
        }
    };
    let mut text = read(out);
    text.extend(err.map(read).unwrap_or_default());
    let text = String::from_utf8_lossy(&text);
    let text = text.trim();
    if text.is_empty() {
        return String::new();
    }
    let start = text.len().saturating_sub(2000);
    let start = (start..text.len())
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(text.len());
    format!("; its output ended: {}", &text[start..])
}

fn code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(-1)
}

fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// The names of the provisioners installed in `beside` and on `PATH`, sorted.
pub fn installed(beside: Option<&Path>) -> Vec<String> {
    // A test's own stand in for whatever this computer has.
    #[cfg(feature = "test-hooks")]
    if let names @ [_, ..] = &IN_PROCESS
        .lock()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>()[..]
    {
        return names.to_vec();
    }
    let path = vendetta_instance::var_os("PATH").unwrap_or_default();
    let names: std::collections::BTreeSet<String> = beside
        .map(Path::to_path_buf)
        .into_iter()
        .chain(std::env::split_paths(&path))
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name();
            let name = file.to_str()?.strip_prefix(PROGRAM_PREFIX)?;
            executable(&entry.path()).then(|| name.to_owned())
        })
        .collect();
    names.into_iter().collect()
}

/// `program` on `PATH`.
pub fn find_on_path(program: &str) -> Option<PathBuf> {
    let path: OsString = vendetta_instance::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|directory| directory.join(program))
        .find(|candidate| executable(candidate))
}

pub fn strings(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| part.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_in_either_runtimes_units() {
        assert_eq!(size("0B"), Some(0));
        assert_eq!(size("512kB"), Some(512_000));
        assert_eq!(size("12.3MB"), Some(12_300_000));
        assert_eq!(size("1.5GiB"), Some(1_610_612_736));
        assert_eq!(size(" 4GiB "), Some(4_294_967_296));
        assert_eq!(size("2TB"), Some(2_000_000_000_000));
        assert_eq!(size("--"), None);
        assert_eq!(size("12 parsecs"), None);
    }

    #[test]
    fn calls_carry_their_method_beside_the_program_and_deadline() {
        let call = Call {
            request: Request::Start {
                name: "vendetta-groceries".into(),
            },
            program: None,
            settings: None,
            deadline_ms: 30_000,
        };
        let text = serde_json::to_string(&call).unwrap();
        assert_eq!(
            text,
            r#"{"method":"start","params":{"name":"vendetta-groceries"},"program":null,"deadline_ms":30000}"#
        );
        assert_eq!(serde_json::from_str::<Call>(&text).unwrap(), call);
        let unit = r#"{"method":"image_user","program":"/bin/podman","deadline_ms":1}"#;
        assert_eq!(
            serde_json::from_str::<Call>(unit).unwrap().request,
            Request::ImageUser
        );
    }

    #[test]
    fn host_calls_go_on_stdin_never_argv() {
        let root = tempfile::tempdir().unwrap();
        let program = root.path().join("vendetta-provision-stand");
        let argv = root.path().join("argv");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\necho \"$@\" > {}\nread -r line\ncase \"$line\" in *SECRETCODE*) echo '{{\"ok\":7}}';; *) echo '{{\"error\":\"no request\"}}';; esac\n",
                argv.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let driver = Driver {
            name: "stand".into(),
            path: program,
            program: None,
            env: Vec::new(),
            settings: None,
        };
        let spec = host::HostSpec {
            name: "lab".into(),
            image: "img".into(),
            cpus: 1,
            memory: "1g".into(),
            disk: "4G".into(),
            repository: None,
            version: None,
            commit: None,
            config: String::new(),
            enroll: host::Enroll {
                url: "http://c".into(),
                code: "SECRETCODE".into(),
                worker_name: "lab".into(),
                tags: vec![],
            },
            host_loopback: false,
        };
        let answer: u32 = driver
            .host(host::HostRequest::Create { spec }, Duration::from_secs(10))
            .unwrap();
        assert_eq!(answer, 7);
        assert_eq!(std::fs::read_to_string(&argv).unwrap(), "host -\n");
    }

    #[test]
    fn a_requests_calls_share_its_time() {
        let now = Instant::now();
        let s = Duration::from_secs;
        assert_eq!(left(s(3), now + s(10), now), s(3));
        assert_eq!(left(s(1800), now + s(10), now), s(10));
        // Over, there is time to undo what was begun, before the core ends it all.
        assert_eq!(left(s(3), now, now), s(3));
        assert_eq!(left(s(1800), now, now + s(1)), UNDOING - s(1));
        assert_eq!(left(s(1800), now, now + GRACE), Duration::ZERO);
    }

    /// A provisioner in the middle of a request: a copy of this test binary, which runs only this.
    #[test]
    #[ignore = "run by a_killed_provisioners_calls_end_with_it"]
    fn a_provisioner_to_kill() {
        let Some(folder) = vendetta_instance::var_os("VENDETTA_TEST_PROVISIONER") else {
            return;
        };
        let _ = REQUEST_ENDS.set(Instant::now() + Duration::from_secs(60));
        let mut call = vendetta_instance::command("/bin/sh");
        // Reads a pipe it holds open itself, so only a signal ends it.
        let script = "exec 3>said 4<>never; echo up >&3; read -r line <&4";
        call.current_dir(folder).args(["-c", script]);
        let _ = bounded(call, Duration::from_secs(60));
    }

    #[test]
    fn a_killed_provisioners_calls_end_with_it() {
        use std::os::unix::ffi::OsStrExt;
        let temp = tempfile::tempdir().unwrap();
        for name in ["said", "never"] {
            let path = temp.path().join(name);
            let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
            // SAFETY: a live NUL-terminated path, which mkfifo does not keep.
            assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        }
        let mut provisioner = vendetta_instance::command(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "tests::a_provisioner_to_kill"])
            .env("VENDETTA_TEST_PROVISIONER", temp.path())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let (sender, read) = std::sync::mpsc::channel();
        let said = temp.path().join("said");
        std::thread::spawn(move || {
            let mut said = std::fs::File::open(said).unwrap();
            let mut up = [0; 3];
            sender.send(said.read_exact(&mut up).map(|()| 3)).unwrap();
            // Its end, once nothing of the call holds the pipe any more.
            sender.send(said.read(&mut up)).unwrap();
        });
        let next = || read.recv_timeout(Duration::from_secs(20));
        assert_eq!(next().expect("the call never ran").unwrap(), 3);
        provisioner.kill().unwrap();
        provisioner.wait().unwrap();
        assert_eq!(next().expect("the call goes on").unwrap(), 0);
    }

    #[test]
    fn a_failed_calls_last_words_are_read_before_its_group_ends() {
        let run = |script: &str| {
            let mut command = vendetta_instance::command("/bin/sh");
            command.args(["-c", script]);
            command.stdout(Stdio::piped()).stderr(Stdio::piped());
            let child = OwnedChild::spawn(&mut command).unwrap();
            let limit = Duration::from_secs(60);
            answered(child, OwnedChild::wait_until, None, limit, MAX_ANSWER).unwrap()
        };
        // Passed on by a helper that is slower than the command.
        let ran = run("(sleep 0.2; echo no such volume >&2) & exit 125");
        assert_eq!((ran.code, ran.stderr.as_str()), (125, "no such volume\n"));
        // One that says nothing holds up the answer no longer than that, and ends.
        let started = Instant::now();
        assert_eq!(run("sleep 30 & echo gone >&2; exit 3").stderr, "gone\n");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn calls_past_their_deadline_are_killed_with_their_children() {
        let mut command = vendetta_instance::command("/bin/sh");
        command.args(["-c", "sleep 30 & sleep 30"]);
        let started = Instant::now();
        assert!(bounded(command, Duration::from_millis(100)).is_err());
        // Unkilled, the call would last the sleeper's 30 s.
        assert!(started.elapsed() < Duration::from_secs(10));
        let mut quick = vendetta_instance::command("/bin/echo");
        quick.arg("hi");
        let ran = bounded(quick, Duration::from_secs(5)).unwrap();
        assert!(ran.success());
        assert_eq!(ran.stdout, "hi\n");
    }
}
