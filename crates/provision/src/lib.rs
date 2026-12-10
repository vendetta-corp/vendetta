//! Sandbox provisioners: what makes a sandbox, in neutral terms
//! (docs/plugins.md, "Writing a provisioner"). A provisioner is a program the
//! core runs once per call (`vendetta-provision-NAME call REQUEST`), never a
//! supervised process: [`Driver`] is the core's side, [`run`] a provisioner's
//! `main`. Each call is bounded by its deadline, its process group killed past
//! it; nothing retries. [`host`] is the host contract the same programs
//! may answer as `host REQUEST`.

pub mod host;
pub mod vm_settings;

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    io::Read,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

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
    format!("vendetta-provision-{name}")
}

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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Container {
    pub status: Status,
    pub image: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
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
        let ran = bounded_input(command, input, deadline + GRACE, false)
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
            serde_json::from_str::<Call>(&request)
                .context("A malformed call")
                .and_then(|call| provisioner.call(call))
        }),
        [verb, request] if verb == "host" => request_text(request).and_then(|request| {
            serde_json::from_str::<host::HostCall>(&request)
                .context("A malformed host call")
                .and_then(|call| provisioner.host(call))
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

/// Runs `command` with no input, killing its process group past `deadline`;
/// its output is bounded too.
pub fn bounded(command: Command, deadline: Duration) -> Result<Ran> {
    bounded_with(command, deadline, true)
}

fn bounded_with(command: Command, deadline: Duration, capture_err: bool) -> Result<Ran> {
    bounded_input(command, None, deadline, capture_err)
}

/// [`bounded_with`], `input` written to its stdin and closed.
fn bounded_input(
    mut command: Command,
    input: Option<Vec<u8>>,
    deadline: Duration,
    capture_err: bool,
) -> Result<Ran> {
    let mut child = command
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
        .process_group(0)
        .spawn()
        .with_context(|| format!("Run {}", command.get_program().to_string_lossy()))?;
    let group = child.id() as libc::pid_t;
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
        let _ = (&mut stdout).take(MAX_ANSWER).read_to_end(&mut text);
        text
    });
    let err = child.stderr.take().map(|mut stderr| {
        vendetta_instance::spawn(move || {
            let mut text = Vec::new();
            let _ = (&mut stderr).take(1 << 20).read_to_end(&mut text);
            text
        })
    });
    let end = Instant::now() + deadline;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() > end {
            // SAFETY: kill reads no memory; the group is the child's own.
            unsafe { libc::kill(-group, libc::SIGKILL) };
            let _ = child.wait();
            bail!("timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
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

fn code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(-1)
}

fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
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
            config: String::new(),
            enroll: host::Enroll {
                url: "http://c".into(),
                code: "SECRETCODE".into(),
                worker_name: "lab".into(),
                tags: vec![],
            },
        };
        let answer: u32 = driver
            .host(host::HostRequest::Create { spec }, Duration::from_secs(10))
            .unwrap();
        assert_eq!(answer, 7);
        assert_eq!(std::fs::read_to_string(&argv).unwrap(), "host -\n");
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
