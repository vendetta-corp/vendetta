//! Private Claude Mod transport. Sensitive snapshots and commands never leave memory.
use crate::{
    codex::State, hooks::HookState, interactive::TodoSnapshot, mcp_messages::ToolCall,
    prompts::Delivery, providers::commands::Reported,
};
use anyhow::{Context, Result, bail, ensure};
use muxscope_protocol::{Answer, Provider, Question};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs,
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

const FRESH: Duration = Duration::from_secs(5);
const COMMAND_TIME: Duration = Duration::from_secs(2);
const BODY_LIMIT: usize = 256 * 1024;
const EXTERNAL_LIMIT: usize = 128 * 1024;
/// A command list is larger than any other reply.
const COMMANDS_LIMIT: usize = 512 * 1024;
const IO_TIME: Duration = Duration::from_millis(250);
/// Prompt fates the helper keeps for the worker.
const MAX_FATES: usize = 64;

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Identity {
    provider: String,
    pid: u32,
    process_start: String,
    session_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bootstrap {
    v: u8,
    session_id: String,
    cwd: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    v: u8,
    seq: u64,
    session_id: String,
    cwd: String,
    state: State,
    can_submit: bool,
    question: Option<Question>,
    todos: Option<TodoSnapshot>,
    todos_supported: bool,
    /// Its subagents' calls in flight, as the Mod sends them.
    tools: Vec<Call>,
    /// The same calls as shown; their input is dropped on arrival.
    #[serde(skip)]
    shown: Vec<ToolCall>,
    /// What Claude's status line reads, once the Mod has a reading.
    usage: Option<Usage>,
    /// Escape in the terminal stopped the session, and nobody has typed
    /// there since: Claude drops the Mod's prompts.
    #[serde(default)]
    stopped: bool,
    /// The main loop's permission dialog open now, which the owner can answer
    /// from Muxscope.
    #[serde(default)]
    approval: Option<Approval>,
}
/// A permission dialog as the Mod describes it: which call asks, the first
/// line of each string field of its input, and why Claude asks.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Approval {
    pub(crate) id: String,
    pub(crate) tool: String,
    pub(crate) input: std::collections::BTreeMap<String, String>,
    pub(crate) reason: Option<String>,
}
impl Approval {
    pub(crate) fn validate(&self) -> Result<()> {
        let line = |text: &str, chars: usize| {
            text.chars().count() <= chars && !text.chars().any(|c| c.is_control())
        };
        ensure!(
            self.id.len() == 32
                && self
                    .id
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "Invalid approval id"
        );
        ensure!(
            !self.tool.is_empty() && line(&self.tool, 128),
            "Invalid approval tool"
        );
        ensure!(
            self.input.len() <= 16
                && self
                    .input
                    .iter()
                    .all(|(key, value)| !key.is_empty() && line(key, 64) && line(value, 200)),
            "Invalid approval input"
        );
        ensure!(
            self.reason
                .as_deref()
                .is_none_or(|reason| line(reason, 300)),
            "Invalid approval reason"
        );
        Ok(())
    }
}
/// The account's rate-limit windows as Claude's last response reported them,
/// when the Mod read them as the newest, and what the session has cost so far.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Usage {
    pub(crate) limits: Vec<RateLimit>,
    pub(crate) limits_at_ms: Option<i64>,
    pub(crate) cost_usd: Option<f64>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RateLimit {
    /// `five_hour`, `seven_day`, or a gateway's `spend_limit`.
    pub(crate) kind: String,
    /// Past 100 on an exceeded spend limit.
    pub(crate) used_percent: f64,
    /// ISO 8601.
    pub(crate) resets_at: Option<String>,
}
impl Usage {
    pub(crate) fn valid(&self) -> bool {
        self.limits.len() <= 8
            && self.limits.iter().all(|limit| {
                !limit.kind.is_empty()
                    && limit.kind.len() <= 64
                    && limit.used_percent.is_finite()
                    && (0.0..=1000.0).contains(&limit.used_percent)
                    && limit.resets_at.as_ref().is_none_or(|at| at.len() <= 64)
            })
            && self.limits_at_ms.is_none_or(|at| at >= 0)
            && self
                .cost_usd
                .is_none_or(|cost| cost.is_finite() && cost >= 0.0)
    }
}
/// A subagent's call as the Mod sends it: the tool and the first line of each
/// string field of its input, which the shown line picks from.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    tool: String,
    input: serde_json::Map<String, Value>,
    done: bool,
}
impl Call {
    fn valid(&self) -> bool {
        !self.tool.is_empty()
            && self.tool.len() <= 256
            && self.input.len() <= 16
            && self.input.iter().all(|(key, value)| {
                key.len() <= 64 && value.as_str().is_some_and(|text| text.len() <= 1024)
            })
    }
    fn shown(self) -> ToolCall {
        let (name, detail) = crate::providers::tool_call(&self.tool, &Value::Object(self.input));
        ToolCall {
            name,
            detail,
            done: self.done,
        }
    }
}
/// The session's slash commands as the Mod reads them from `$.command.list()`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandList {
    v: u8,
    session_id: String,
    commands: Vec<Reported>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Poll {
    v: u8,
    session_id: String,
}
#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Settlement {
    Accepted,
    Rejected,
    Uncertain,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settle {
    v: u8,
    id: String,
    session_id: String,
    status: Settlement,
    /// An accepted submission: held for the turn, or already in Claude's input.
    #[serde(default)]
    delivery: Option<Delivery>,
}
/// What became of a prompt after its settlement, as the Mod saw it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fate {
    v: u8,
    session_id: String,
    id: String,
    state: Delivery,
}
#[derive(Deserialize)]
struct External {
    v: u8,
    identity: Identity,
    #[serde(flatten)]
    op: Operation,
}
/// How a prompt names its session: not at all (a manager's brief or team
/// update), or from this text, the owner's request, rather than the prompt.
/// Left out, the Mod names a fresh session from its first prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Naming {
    None,
    From(String),
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Inspect,
    Todos,
    Tools,
    Usage,
    Commands,
    Submit {
        text: String,
        require_idle: bool,
        #[serde(default)]
        naming: Option<Naming>,
    },
    Answer {
        question_id: String,
        #[serde(default)]
        answers: Vec<Answer>,
        cancel: bool,
    },
    Interrupt,
    Approve {
        approval_id: String,
        allow: bool,
    },
}
struct Pending {
    id: String,
    session_id: String,
    command: Option<Value>,
    stream: UnixStream,
    deadline: Instant,
    dispatched: bool,
    queued: Option<Queued>,
    /// A text submission, whose acceptance names its fate by this command's id.
    submit: bool,
}
/// A busy native session queues remote prompts; `$.prompt.submit` settles
/// only at dequeue, and Claude hides a mod's own queue rows from its hooks.
/// Claude's enqueue rows carry no text, so acceptance requires exactly one
/// new enqueue row in the exact conversation while this prompt is in flight.
struct Queued {
    path: PathBuf,
    offset: u64,
}
impl Queued {
    fn new(session_id: &str) -> Option<Self> {
        let path = crate::providers::resolve_session_file(
            muxscope_protocol::Provider::Claude,
            session_id,
            None,
        )
        .ok()??;
        let offset = fs::metadata(&path).ok()?.len();
        Some(Self { path, offset })
    }
    fn recorded(&self, session_id: &str) -> bool {
        use std::io::{BufRead, Seek, SeekFrom};
        let Ok(mut file) = fs::File::open(&self.path) else {
            return false;
        };
        if file.seek(SeekFrom::Start(self.offset)).is_err() {
            return false;
        }
        let reader = std::io::BufReader::new(file.take(4 * 1024 * 1024));
        reader
            .split(b'\n')
            .map_while(Result::ok)
            .filter_map(|line| serde_json::from_slice::<Value>(&line).ok())
            .filter(|record| {
                record["type"] == "queue-operation"
                    && record["operation"] == "enqueue"
                    && record["sessionId"] == session_id
            })
            .count()
            == 1
    }
}
struct Host {
    identity: Identity,
    seq: u64,
    snapshot: Option<Snapshot>,
    healthy: Option<Instant>,
    pending: Option<Pending>,
    settled: Option<(String, String, Settlement)>,
    hook: PathBuf,
    hook_inode: Option<(u64, u64)>,
    /// The persisted observation and when it last changed.
    observed: Option<(State, bool, String, i64)>,
    /// The session's slash commands, as the Mod last sent them.
    commands: Option<Vec<Reported>>,
    /// The newest fates the Mod reported of accepted prompts, by command id.
    deliveries: VecDeque<(String, Delivery)>,
}

fn uid() -> u32 {
    muxscope_protocol::process::uid()
}
fn parent(pid: u32) -> Result<u32> {
    muxscope_protocol::process::info(pid)
        .map(|(parent, _)| parent)
        .context("Missing process parent")
}
fn root_valid(pid: u32, start: &str) -> Result<()> {
    ensure!(
        pid > 1 && !start.is_empty() && crate::codex::process_start(pid) == start,
        "Stale Claude root"
    );
    ensure!(
        muxscope_protocol::process::owner(pid) == Some(uid()),
        "Claude owner mismatch"
    );
    let (_, name) = muxscope_protocol::process::info(pid).context("Missing Claude root")?;
    let args = muxscope_protocol::process::command_line(pid).context("Missing Claude arguments")?;
    ensure!(
        crate::providers::detect::process_provider(&name, &args)
            == Some(muxscope_protocol::Provider::Claude),
        "Not a Claude root"
    );
    Ok(())
}
/// Whether Claude was started with a display name (`-n`/`--name`).
fn named(args: &[u8]) -> bool {
    args.split(|byte| *byte == 0)
        .take_while(|arg| *arg != b"--")
        .any(|arg| arg == b"-n" || arg == b"--name" || arg.starts_with(b"--name="))
}
/// Exact direct child only; descendants and other installed Muxscope copies are not trusted.
pub(crate) fn verify_helper(helper: u32, root: u32, start: &str) -> Result<()> {
    root_valid(root, start)?;
    let helper_start = crate::codex::process_start(helper);
    ensure!(!helper_start.is_empty(), "Missing helper lifetime");
    ensure!(
        helper != root && parent(helper)? == root,
        "Invalid Claude helper parent"
    );
    ensure!(
        muxscope_protocol::process::owner(helper) == Some(uid()),
        "Helper owner mismatch"
    );
    let ours = muxscope_protocol::process::program(std::process::id())
        .context("Missing own executable")?;
    let theirs =
        muxscope_protocol::process::program(helper).context("Missing helper executable")?;
    let path = |pid| muxscope_protocol::process::executable(pid).context("Missing executable path");
    // Reinstalling replaces the binary at the same path; long-lived workers and
    // restarted helpers then run different inodes of the same installation.
    ensure!(
        (ours.dev() == theirs.dev() && ours.ino() == theirs.ino())
            || installation(&path(std::process::id())?) == installation(&path(helper)?),
        "Helper executable mismatch"
    );
    ensure!(
        crate::codex::process_start(helper) == helper_start,
        "Helper lifetime changed"
    );
    Ok(())
}

/// The installed path of a running executable, including one replaced since start.
fn installation(link: &Path) -> &Path {
    link.to_str()
        .and_then(|link| link.strip_suffix(" (deleted)"))
        .map_or(link, Path::new)
}

/// Native markers remain after helper death so classic Stop cannot resurrect Idle.
pub(crate) fn record_fresh(path: &Path, hook: &HookState) -> Option<bool> {
    let name = path.file_name()?.to_str()?;
    if !name.starts_with("claude-native-") {
        return None;
    }
    let valid = || -> Result<()> {
        ensure!(hook.provider == Provider::Claude, "Invalid native provider");
        let prefix = format!("claude-native-{}-{}-", hook.pid, hook.process_start);
        let suffix = name
            .strip_prefix(&prefix)
            .and_then(|s| s.strip_suffix(".json"))
            .context("Invalid native filename")?;
        let (helper, helper_start) = suffix.split_once('-').context("Missing helper lifetime")?;
        let helper: u32 = helper.parse()?;
        ensure!(
            !helper_start.is_empty() && crate::codex::process_start(helper) == helper_start,
            "Stale helper lifetime"
        );
        verify_helper(helper, hook.pid, &hook.process_start)?;
        ensure!(
            crate::codex::process_start(helper) == helper_start,
            "Helper lifetime changed"
        );
        let meta = fs::symlink_metadata(path)?;
        ensure!(
            meta.is_file() && meta.uid() == uid() && meta.mode() & 0o777 == 0o600,
            "Unsafe native marker"
        );
        ensure!(
            matches!(
                hook.detail.as_str(),
                "claude-native-running"
                    | "claude-native-idle"
                    | "claude-native-input"
                    | "claude-native-approval"
                    | "claude-native-unknown"
            ),
            "Invalid native detail"
        );
        let age = chrono::Utc::now()
            .timestamp_millis()
            .checked_sub(hook.heartbeat_ms)
            .context("Invalid native timestamp")?;
        ensure!(
            (0..=FRESH.as_millis() as i64).contains(&age),
            "Stale native marker"
        );
        Ok(())
    };
    Some(valid().is_ok())
}

fn peer(stream: &UnixStream) -> Result<(u32, u32)> {
    muxscope_protocol::process::peer(stream).context("Missing peer identity")
}
fn valid_session(session: &str) -> bool {
    !session.is_empty() && session.len() <= 4096 && !session.chars().any(char::is_control)
}
fn valid_cwd(cwd: &str) -> bool {
    cwd.len() <= 4096 && Path::new(cwd).is_absolute() && !cwd.contains('\0')
}
fn private_dir(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), "Private directory must be absolute");
    let mut current = PathBuf::new();
    for component in path.components() {
        ensure!(
            matches!(component, Component::RootDir | Component::Normal(_)),
            "Invalid private directory"
        );
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(meta) => ensure!(
                meta.is_dir() && !meta.file_type().is_symlink(),
                "Unsafe directory component"
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::DirBuilder::new().mode(0o700).create(&current)?
            }
            Err(e) => return Err(e.into()),
        }
    }
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.uid() == uid() && meta.mode() & 0o777 == 0o700,
        "Directory must be owned mode 0700"
    );
    Ok(())
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SocketOwner {
    root: u32,
    root_start: String,
    helper: u32,
    helper_start: String,
    uid: u32,
    dev: u64,
    ino: u64,
}

fn same_private_socket(meta: &fs::Metadata, owner: &SocketOwner) -> bool {
    meta.file_type().is_socket()
        && meta.uid() == owner.uid
        && meta.mode() & 0o777 == 0o600
        && meta.dev() == owner.dev
        && meta.ino() == owner.ino
}

fn lifetime_gone(pid: u32, start: &str) -> Result<bool> {
    ensure!(
        pid > 1 && !start.is_empty() && start.bytes().all(|byte| byte.is_ascii_digit()),
        "Invalid helper lifetime"
    );
    let actual = muxscope_protocol::process::process_start(pid);
    if actual.is_empty() {
        ensure!(
            !muxscope_protocol::process::alive(pid),
            "Unknown helper lifetime"
        );
        return Ok(true);
    }
    Ok(actual != start || muxscope_protocol::process::zombie(pid))
}

fn reclaim_socket(path: &Path, root: u32, root_start: &str) -> Result<()> {
    reclaim_owned_socket(path, root, root_start, None)
}

fn reclaim_owned_socket(
    path: &Path,
    root: u32,
    root_start: &str,
    helper: Option<(u32, &str)>,
) -> Result<()> {
    private_dir(path.parent().context("Missing socket directory")?)?;
    let socket = match fs::symlink_metadata(path) {
        Ok(meta) => Some(meta),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let provenance = path.with_extension("owner");
    // Never follow a replacement symlink or block on a FIFO.
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&provenance)
    {
        Ok(file) => file,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && socket.is_none()
                && fs::symlink_metadata(&provenance)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.uid() == uid() && meta.mode() & 0o777 == 0o600 && meta.len() <= 4096,
        "Unsafe socket provenance"
    );
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4096, "Oversized socket provenance");
    let owner: SocketOwner = serde_json::from_slice(&bytes)?;
    ensure!(
        owner.root == root && owner.root_start == root_start && owner.uid == uid(),
        "Socket root mismatch"
    );
    ensure!(
        helper.is_none_or(|(pid, start)| owner.helper == pid && owner.helper_start == start),
        "Companion socket helper mismatch"
    );
    ensure!(
        lifetime_gone(owner.helper, &owner.helper_start)?,
        "Socket owner is not provably stale"
    );
    if let Some(socket) = &socket {
        ensure!(
            same_private_socket(socket, &owner),
            "Socket identity mismatch"
        );
        match crate::interactive::connect(path, Instant::now() + IO_TIME) {
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => (),
            _ => bail!("Stale socket still accepts connections or has unknown state"),
        }
        ensure!(
            same_private_socket(&fs::symlink_metadata(path)?, &owner),
            "Socket replaced during recovery"
        );
    } else {
        ensure!(
            fs::symlink_metadata(path)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
            "Socket appeared during orphan recovery"
        );
    }
    // Recover the dead helper's control endpoint before discarding the external
    // endpoint's provenance, which is our only authoritative link to that helper.
    if helper.is_none()
        && path
            .file_name()
            .is_some_and(|name| name == format!("claude-{root}-{root_start}.sock").as_str())
    {
        let control = path
            .parent()
            .context("Missing socket directory")?
            .join(format!(
                "claude-control-{}-{}.sock",
                owner.helper, owner.helper_start
            ));
        reclaim_owned_socket(
            &control,
            root,
            root_start,
            Some((owner.helper, &owner.helper_start)),
        )?;
    }
    let current = fs::symlink_metadata(&provenance)?;
    ensure!(
        current.dev() == meta.dev()
            && current.ino() == meta.ino()
            && current.is_file()
            && current.uid() == owner.uid
            && current.mode() & 0o777 == 0o600,
        "Socket provenance replaced"
    );
    if socket.is_some() {
        ensure!(
            same_private_socket(&fs::symlink_metadata(path)?, &owner),
            "Socket replaced during companion recovery"
        );
        fs::remove_file(path)?;
    }
    fs::remove_file(provenance)?;
    Ok(())
}

struct Socket {
    listener: UnixListener,
    path: PathBuf,
    dev: u64,
    ino: u64,
    owner_inode: Option<(u64, u64)>,
}
impl Socket {
    fn bind(path: PathBuf, root: u32, root_start: &str, helper_start: &str) -> Result<Self> {
        reclaim_socket(&path, root, root_start)?;
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let meta = fs::symlink_metadata(&path)?;
        listener.set_nonblocking(true)?;
        let mut socket = Self {
            listener,
            path,
            dev: meta.dev(),
            ino: meta.ino(),
            owner_inode: None,
        };
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(socket.path.with_extension("owner"))?;
        let meta = file.metadata()?;
        socket.owner_inode = Some((meta.dev(), meta.ino()));
        serde_json::to_writer(
            &mut file,
            &SocketOwner {
                root,
                root_start: root_start.into(),
                helper: std::process::id(),
                helper_start: helper_start.into(),
                uid: uid(),
                dev: socket.dev,
                ino: socket.ino,
            },
        )?;
        Ok(socket)
    }
}
impl Drop for Socket {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|m| {
            m.dev() == self.dev
                && m.ino() == self.ino
                && m.uid() == uid()
                && m.file_type().is_socket()
        }) {
            let _ = fs::remove_file(&self.path);
            let provenance = self.path.with_extension("owner");
            if fs::symlink_metadata(&provenance).is_ok_and(|m| {
                self.owner_inode == Some((m.dev(), m.ino())) && m.uid() == uid() && m.is_file()
            }) {
                let _ = fs::remove_file(provenance);
            }
        }
    }
}
fn read_line(reader: &mut impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut byte = [0];
    while bytes.len() < limit {
        ensure!(reader.read(&mut byte)? == 1, "Truncated frame");
        if byte[0] == b'\n' {
            return Ok(bytes);
        }
        bytes.push(byte[0]);
    }
    bail!("Frame exceeds limit")
}
// A fixed wall-clock deadline applies across every read, including trickled bytes.
struct DeadlineReader<'a, R> {
    reader: &'a mut R,
    deadline: Instant,
}
impl<R: Read + AsRawFd> Read for DeadlineReader<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        #[repr(C)]
        struct PollFd {
            fd: i32,
            events: i16,
            revents: i16,
        }
        unsafe extern "C" {
            fn poll(fds: *mut PollFd, count: std::ffi::c_ulong, timeout: i32) -> i32;
        }
        let Some(remaining) = self.deadline.checked_duration_since(Instant::now()) else {
            return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
        };
        let mut fd = PollFd {
            fd: self.reader.as_raw_fd(),
            events: 1,
            revents: 0,
        };
        let result = unsafe {
            poll(
                &mut fd,
                1,
                remaining.as_millis().min(i32::MAX as u128) as i32,
            )
        };
        if result < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if result == 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
        }
        self.reader.read(bytes)
    }
}
struct DeadlineWriter<'a> {
    stream: &'a mut UnixStream,
    deadline: Instant,
}
impl Write for DeadlineWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let remaining = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|remaining| !remaining.is_zero())
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::TimedOut))?;
        self.stream.set_write_timeout(Some(remaining))?;
        self.stream.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn http(stream: &mut UnixStream) -> Result<(String, Vec<u8>)> {
    let deadline = Instant::now() + IO_TIME;
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        ensure!(
            header.len() < 8192 && Instant::now() < deadline,
            "HTTP header exceeds limit"
        );
        stream.set_read_timeout(Some(
            deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1)),
        ))?;
        let mut byte = [0];
        stream.read_exact(&mut byte)?;
        header.push(byte[0]);
    }
    let header = std::str::from_utf8(&header)?;
    let mut lines = header.split("\r\n");
    let request = lines.next().context("Missing HTTP request")?;
    let fields: Vec<_> = request.split(' ').collect();
    ensure!(
        fields.len() == 3
            && fields[0] == "POST"
            && fields[2] == "HTTP/1.1"
            && matches!(
                fields[1],
                "/state" | "/poll" | "/settle" | "/commands" | "/delivery"
            ),
        "Invalid HTTP request"
    );
    let mut length = None;
    for line in lines.filter(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').context("Invalid HTTP header")?;
        ensure!(
            !name.eq_ignore_ascii_case("transfer-encoding"),
            "Chunked framing prohibited"
        );
        if name.eq_ignore_ascii_case("content-length") {
            ensure!(
                length.is_none()
                    && !value.trim().is_empty()
                    && value.trim().bytes().all(|b| b.is_ascii_digit()),
                "Invalid content length"
            );
            length = Some(value.trim().parse::<usize>()?);
        }
    }
    let length = length.context("Content length required")?;
    ensure!(length <= BODY_LIMIT, "HTTP body exceeds limit");
    let mut body = vec![0; length];
    stream.set_read_timeout(Some(
        deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1)),
    ))?;
    DeadlineReader {
        reader: stream,
        deadline,
    }
    .read_exact(&mut body)?;
    Ok((fields[1].to_owned(), body))
}
fn respond_http(stream: &mut UnixStream, result: Result<Value>) {
    let (status, value) = match result {
        Ok(value) => ("200 OK", value),
        Err(_) => ("400 Bad Request", json!({"v":1,"ok":false})),
    };
    if let Ok(body) = serde_json::to_vec(&value) {
        let mut writer = DeadlineWriter {
            stream,
            deadline: Instant::now() + IO_TIME,
        };
        let _ = write!(writer, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).and_then(|_| writer.write_all(&body));
    }
}
fn respond_external(stream: &mut UnixStream, value: &Value) {
    let limit = if value.get("commands").is_some() {
        COMMANDS_LIMIT
    } else {
        EXTERNAL_LIMIT
    };
    if let Ok(mut body) = serde_json::to_vec(value) {
        if body.len() >= limit {
            return;
        }
        body.push(b'\n');
        let _ = DeadlineWriter {
            stream,
            deadline: Instant::now() + IO_TIME,
        }
        .write_all(&body);
    }
}

impl Host {
    fn fresh(&self) -> bool {
        self.healthy.is_some_and(|at| at.elapsed() < FRESH)
    }
    fn ready(&self) -> bool {
        self.fresh()
            && self.pending.is_none()
            && self.snapshot.as_ref().is_some_and(|s| {
                s.can_submit
                    && s.question.is_none()
                    && matches!(s.state, State::Idle | State::Running)
            })
    }
    fn response(&self) -> Value {
        json!({"v":1,"identity":self.identity,"ok":true,"images_supported":false,"can_submit":self.ready()})
    }
    fn finish(&mut self, status: Settlement, delivery: Option<Delivery>) {
        if let Some(mut pending) = self.pending.take() {
            let mut response = json!({"v":1,"identity":{"provider":Provider::Claude,"pid":self.identity.pid,"process_start":self.identity.process_start,"session_id":pending.session_id},"ok":status == Settlement::Accepted,"images_supported":false,"can_submit":false});
            if status == Settlement::Accepted {
                response["submitted"] = json!(true);
                // An accepted submission names its fate by its command id.
                if pending.submit
                    && let Some(delivery) = delivery.filter(|d| *d != Delivery::Dropped)
                {
                    response["prompt"] = json!(pending.id);
                    response["delivery"] = json!(delivery);
                }
            } else {
                response["error"] = json!(if status == Settlement::Rejected {
                    "unavailable"
                } else {
                    "uncertain"
                });
                response["rejected"] = json!(status == Settlement::Rejected);
            }
            respond_external(&mut pending.stream, &response);
            self.settled = Some((pending.id, pending.session_id, status));
        }
    }
    fn expire(&mut self) {
        let status = match &self.pending {
            Some(p)
                if p.dispatched && p.queued.as_ref().is_some_and(|q| q.recorded(&p.session_id)) =>
            {
                Settlement::Accepted
            }
            Some(p) if p.dispatched => Settlement::Uncertain,
            _ => Settlement::Rejected,
        };
        // Accepted by its row in Claude's own queue, it waits there.
        self.finish(status, Some(Delivery::Waiting));
    }
    /// A fate the Mod reported, kept for the worker to read; the newest 64.
    fn report(&mut self, id: String, state: Delivery) {
        self.deliveries.retain(|(known, _)| *known != id);
        if self.deliveries.len() >= MAX_FATES {
            self.deliveries.pop_front();
        }
        self.deliveries.push_back((id, state));
    }
    fn invalidate(&mut self) {
        let status = if self.pending.as_ref().is_some_and(|p| p.dispatched) {
            Settlement::Uncertain
        } else {
            Settlement::Rejected
        };
        self.finish(status, None);
        self.snapshot = None;
        self.healthy = None;
    }
    fn persist(&mut self) -> Result<()> {
        let state = if self.fresh() {
            self.snapshot
                .as_ref()
                .map(|s| s.state)
                .unwrap_or(State::Unknown)
        } else {
            State::Unknown
        };
        let detail = match state {
            State::Running => "claude-native-running",
            State::Idle => "claude-native-idle",
            State::Input => "claude-native-input",
            State::Approval => "claude-native-approval",
            State::Unknown => "claude-native-unknown",
        };
        let question = self.fresh() && self.snapshot.as_ref().is_some_and(|s| s.question.is_some());
        let now = chrono::Utc::now().timestamp_millis();
        // Heartbeats prove liveness only; activity time moves on observed changes.
        let updated_ms = match &self.observed {
            Some((was, asked, session, at))
                if *was == state && *asked == question && *session == self.identity.session_id =>
            {
                *at
            }
            _ => now,
        };
        let record = HookState {
            provider: Provider::Claude.to_string(),
            pid: self.identity.pid,
            process_start: self.identity.process_start.clone(),
            session_id: self.identity.session_id.clone(),
            state,
            activity: None,
            question_pending: Some(question),
            detail: detail.into(),
            updated_ms,
            heartbeat_ms: now,
        };
        match (self.hook_inode, fs::symlink_metadata(&self.hook)) {
            (None, Err(e)) if e.kind() == std::io::ErrorKind::NotFound => (),
            (Some((dev, ino)), Ok(meta))
                if meta.is_file()
                    && meta.uid() == uid()
                    && meta.dev() == dev
                    && meta.ino() == ino => {}
            _ => bail!("Native marker ownership changed"),
        }
        let temporary = self.hook.with_extension("tmp");
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&serde_json::to_vec(&record)?)?;
        let meta = file.metadata()?;
        fs::rename(temporary, &self.hook)?;
        self.hook_inode = Some((meta.dev(), meta.ino()));
        self.observed = Some((
            state,
            question,
            self.identity.session_id.clone(),
            updated_ms,
        ));
        Ok(())
    }
    fn control(&mut self, path: &str, bytes: &[u8]) -> Result<Value> {
        if self.healthy.is_some() && !self.fresh() {
            self.invalidate();
        }
        match path {
            "/state" => {
                let mut snapshot: Snapshot = serde_json::from_slice(bytes)?;
                ensure!(
                    snapshot.v == 1
                        && snapshot.seq > self.seq
                        && valid_session(&snapshot.session_id)
                        && valid_cwd(&snapshot.cwd),
                    "Invalid state update"
                );
                if let Some(question) = &snapshot.question {
                    question.validate()?;
                }
                if let Some(approval) = &snapshot.approval {
                    ensure!(snapshot.state == State::Approval, "An approval outside one");
                    approval.validate()?;
                }
                if let Some(todos) = &snapshot.todos {
                    ensure!(snapshot.todos_supported, "Unsupported todos");
                    todos.validate()?;
                }
                ensure!(
                    snapshot.tools.len() <= 4 && snapshot.tools.iter().all(Call::valid),
                    "Invalid subagent calls"
                );
                ensure!(
                    snapshot.usage.as_ref().is_none_or(Usage::valid),
                    "Invalid usage"
                );
                snapshot.shown = std::mem::take(&mut snapshot.tools)
                    .into_iter()
                    .map(Call::shown)
                    .collect();
                if snapshot.session_id != self.identity.session_id {
                    self.invalidate();
                    self.settled = None;
                    self.commands = None;
                    self.identity.session_id = snapshot.session_id.clone();
                }
                self.seq = snapshot.seq;
                self.snapshot = Some(snapshot);
                self.healthy = Some(Instant::now());
                self.persist()?;
                Ok(json!({"v":1,"ok":true}))
            }
            "/commands" => {
                let list: CommandList = serde_json::from_slice(bytes)?;
                ensure!(
                    list.v == 1 && list.session_id == self.identity.session_id,
                    "Stale command list"
                );
                Reported::validate(&list.commands)?;
                self.commands = Some(list.commands);
                Ok(json!({"v":1,"ok":true}))
            }
            "/poll" => {
                let poll: Poll = serde_json::from_slice(bytes)?;
                ensure!(
                    poll.v == 1 && poll.session_id == self.identity.session_id,
                    "Stale poll"
                );
                // Poll proves liveness, but cannot revive a snapshot invalidated by staleness.
                self.healthy = Some(Instant::now());
                self.persist()?;
                // Parsing and persistence can cross the deadline checked by the event loop.
                // An expired command that has never left this process is definitely rejected.
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|pending| Instant::now() >= pending.deadline)
                {
                    self.expire();
                }
                let command = self.pending.as_mut().and_then(|pending| {
                    let command = pending.command.take();
                    if command.is_some() {
                        pending.dispatched = true;
                    }
                    command
                });
                Ok(json!({"v":1,"command":command}))
            }
            "/settle" => {
                let settle: Settle = serde_json::from_slice(bytes)?;
                ensure!(
                    settle.v == 1 && settle.session_id == self.identity.session_id,
                    "Stale settlement"
                );
                if let Some((id, session, status)) = &self.settled
                    && id == &settle.id
                    && session == &settle.session_id
                    && *status == Settlement::Accepted
                    && settle.status == Settlement::Accepted
                {
                    return Ok(json!({"v":1,"ok":true}));
                }
                ensure!(
                    self.pending.as_ref().is_some_and(|p| p.dispatched
                        && p.id == settle.id
                        && p.session_id == settle.session_id
                        && Instant::now() < p.deadline),
                    "Unknown settlement"
                );
                self.finish(settle.status, settle.delivery);
                Ok(json!({"v":1,"ok":true}))
            }
            "/delivery" => {
                let fate: Fate = serde_json::from_slice(bytes)?;
                ensure!(
                    fate.v == 1
                        && fate.session_id == self.identity.session_id
                        && fate.id.len() == 32
                        && fate
                            .id
                            .bytes()
                            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                        && fate.state != Delivery::Waiting,
                    "Invalid prompt delivery"
                );
                self.report(fate.id, fate.state);
                Ok(json!({"v":1,"ok":true}))
            }
            _ => bail!("Invalid control route"),
        }
    }
    fn external(&mut self, mut stream: UnixStream) -> Result<()> {
        // macOS hands on the listener's nonblocking mode.
        stream.set_nonblocking(false)?;
        ensure!(peer(&stream)?.1 == uid(), "External owner mismatch");
        stream.set_read_timeout(Some(IO_TIME))?;
        let bytes = read_line(
            &mut std::io::BufReader::new(DeadlineReader {
                reader: &mut stream,
                deadline: Instant::now() + IO_TIME,
            }),
            EXTERNAL_LIMIT,
        )?;
        let request: External = serde_json::from_slice(&bytes)?;
        let mut response = self.response();
        let result = self.operation(request, &mut response);
        match result {
            Ok(Some(command)) => {
                let id = nonce()?;
                let mut command = command;
                command["id"] = json!(id);
                command["session_id"] = json!(self.identity.session_id);
                let running = self
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.state == State::Running);
                let submit = command["op"] == "submit";
                let queued = (submit && running)
                    .then(|| Queued::new(&self.identity.session_id))
                    .flatten();
                self.pending = Some(Pending {
                    id,
                    session_id: self.identity.session_id.clone(),
                    command: Some(command),
                    stream,
                    deadline: Instant::now() + COMMAND_TIME,
                    dispatched: false,
                    queued,
                    submit,
                });
            }
            Ok(None) => respond_external(&mut stream, &response),
            Err(_) => {
                response["ok"] = json!(false);
                response["error"] = json!("unavailable");
                response["rejected"] = json!(true);
                respond_external(&mut stream, &response);
            }
        }
        Ok(())
    }
    fn operation(&self, request: External, response: &mut Value) -> Result<Option<Value>> {
        ensure!(
            request.v == 1 && request.identity == self.identity,
            "Stale interactive identity"
        );
        match request.op {
            Operation::Inspect => {
                response["deliveries"] = json!(
                    self.deliveries
                        .iter()
                        .map(|(id, state)| json!({"id": id, "state": state}))
                        .collect::<Vec<_>>()
                );
                response["question"] = if self.fresh() {
                    json!(self.snapshot.as_ref().and_then(|s| s.question.as_ref()))
                } else {
                    Value::Null
                };
                response["stopped"] =
                    json!(self.fresh() && self.snapshot.as_ref().is_some_and(|s| s.stopped));
                response["approval"] = if self.fresh() {
                    json!(self.snapshot.as_ref().and_then(|s| s.approval.as_ref()))
                } else {
                    Value::Null
                };
                Ok(None)
            }
            Operation::Todos => {
                response["supported"] = json!(
                    self.fresh() && self.snapshot.as_ref().is_some_and(|s| s.todos_supported)
                );
                response["todos"] = if self.fresh() {
                    json!(self.snapshot.as_ref().and_then(|s| s.todos.as_ref()))
                } else {
                    Value::Null
                };
                Ok(None)
            }
            Operation::Tools => {
                response["tools"] = json!(
                    self.snapshot
                        .as_ref()
                        .filter(|_| self.fresh())
                        .map_or(&[][..], |s| s.shown.as_slice())
                );
                Ok(None)
            }
            Operation::Usage => {
                // With the Claude configuration it counts for: one account's
                // sessions share their limits.
                response["usage"] = json!(
                    self.snapshot
                        .as_ref()
                        .filter(|_| self.fresh())
                        .and_then(|s| s.usage.as_ref())
                );
                response["config"] = json!(
                    std::env::var_os("CLAUDE_CONFIG_DIR")
                        .filter(|dir| !dir.is_empty())
                        .map(PathBuf::from)
                        .or_else(|| std::env::var_os("HOME")
                            .map(|home| PathBuf::from(home).join(".claude")))
                        .and_then(|dir| fs::canonicalize(dir).ok())
                );
                Ok(None)
            }
            Operation::Commands => {
                // Only a live Mod's list for this session; reading runs nothing.
                let commands = self.commands.as_ref().filter(|_| self.fresh());
                response["supported"] = json!(commands.is_some());
                response["commands"] = json!(commands);
                Ok(None)
            }
            Operation::Submit {
                text,
                require_idle,
                naming,
            } => {
                ensure!(
                    self.ready() && !text.trim().is_empty() && text.len() <= 64 * 1024,
                    "Submission unavailable"
                );
                ensure!(
                    !require_idle
                        || self
                            .snapshot
                            .as_ref()
                            .is_some_and(|s| s.state == State::Idle),
                    "Submission requires idle"
                );
                let mut command = json!({"op":"submit","text":text,"require_idle":require_idle});
                // A shared conversation's prompts start with their sender's
                // line; the session is named from what follows it.
                let naming = match naming {
                    None if muxscope_protocol::sharing::read_sender(&text).is_some() => Some(
                        Naming::From(muxscope_protocol::sharing::without_sender(&text).to_owned()),
                    ),
                    Some(Naming::From(from)) => Some(Naming::From(
                        muxscope_protocol::sharing::without_sender(&from).to_owned(),
                    )),
                    naming => naming,
                };
                match naming {
                    Some(Naming::None) => command["naming"] = json!("none"),
                    Some(Naming::From(from)) => {
                        ensure!(
                            !from.trim().is_empty() && from.len() <= 64 * 1024,
                            "Invalid naming text"
                        );
                        command["naming"] = json!({ "from": from });
                    }
                    None => {}
                }
                Ok(Some(command))
            }
            Operation::Answer {
                question_id,
                answers,
                cancel,
            } => {
                ensure!(self.fresh() && self.pending.is_none(), "Answer unavailable");
                let question = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.question.as_ref())
                    .context("Missing question")?;
                ensure!(question.id == question_id, "Stale question");
                ensure!(!cancel || answers.is_empty(), "Invalid cancellation");
                if !cancel {
                    question.validate_answers(&answers)?;
                }
                Ok(Some(
                    json!({"op":"answer","question_id":question_id,"answers":answers,"cancel":cancel}),
                ))
            }
            Operation::Interrupt => {
                // The Mod repeats these guards and aborts only the main loop's turn.
                ensure!(
                    self.fresh()
                        && self.pending.is_none()
                        && self
                            .snapshot
                            .as_ref()
                            .is_some_and(|s| s.state == State::Running && s.question.is_none()),
                    "Interrupt unavailable"
                );
                Ok(Some(json!({"op":"interrupt"})))
            }
            Operation::Approve { approval_id, allow } => {
                // The Mod repeats these guards against its own open dialog.
                ensure!(
                    self.fresh() && self.pending.is_none(),
                    "Approval unavailable"
                );
                let approval = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.approval.as_ref())
                    .context("No permission dialog to answer")?;
                ensure!(approval.id == approval_id, "Stale approval");
                Ok(Some(
                    json!({"op":"approve","approval_id":approval_id,"allow":allow}),
                ))
            }
        }
    }
}
fn nonce() -> Result<String> {
    let mut bytes = [0u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut value = String::with_capacity(32);
    for byte in bytes {
        value.push(HEX[(byte >> 4) as usize] as char);
        value.push(HEX[(byte & 15) as usize] as char);
    }
    Ok(value)
}

fn wait_listeners(
    control: &UnixListener,
    external: &UnixListener,
    deadline: Instant,
) -> std::io::Result<()> {
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    unsafe extern "C" {
        fn poll(fds: *mut PollFd, count: std::ffi::c_ulong, timeout: i32) -> i32;
    }
    let mut descriptors = [
        PollFd {
            fd: control.as_raw_fd(),
            events: 1,
            revents: 0,
        },
        PollFd {
            fd: external.as_raw_fd(),
            events: 1,
            revents: 0,
        },
    ];
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Ok(());
        };
        let timeout = remaining
            .as_millis()
            .saturating_add(1)
            .min(i32::MAX as u128) as i32;
        let result = unsafe {
            poll(
                descriptors.as_mut_ptr(),
                descriptors.len() as std::ffi::c_ulong,
                timeout,
            )
        };
        if result >= 0 {
            if descriptors
                .iter()
                .any(|descriptor| descriptor.revents & (8 | 16 | 32) != 0)
            {
                return Err(std::io::Error::other("Bridge listener became unavailable"));
            }
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn wake_deadline(host: &Host, health: Instant) -> Instant {
    let mut deadline = health;
    if let Some(pending) = &host.pending {
        deadline = deadline.min(pending.deadline);
    }
    if let Some(healthy) = host.healthy {
        deadline = deadline.min(healthy + FRESH);
    }
    deadline
}

pub(crate) fn run() -> Result<()> {
    let root = parent(std::process::id())?;
    let start = crate::codex::process_start(root);
    verify_helper(std::process::id(), root, &start)?;
    // Duplicate the inherited descriptor without closing or buffering the caller's stdin.
    let stdin = unsafe { std::os::fd::BorrowedFd::borrow_raw(0) }.try_clone_to_owned()?;
    let mut stdin = fs::File::from(stdin);
    let bootstrap_bytes = read_line(
        &mut std::io::BufReader::new(DeadlineReader {
            reader: &mut stdin,
            deadline: Instant::now() + Duration::from_secs(3),
        }),
        16 * 1024,
    )?;
    let bootstrap: Bootstrap = serde_json::from_slice(&bootstrap_bytes)
        .map_err(|_| anyhow::anyhow!("Invalid bridge bootstrap"))?;
    ensure!(
        bootstrap.v == 1 && valid_session(&bootstrap.session_id) && valid_cwd(&bootstrap.cwd),
        "Invalid bridge bootstrap"
    );
    let directory = crate::interactive::directory()?;
    private_dir(&directory)?;
    let hooks = crate::hooks::directory();
    private_dir(&hooks)?;
    let helper_start = crate::codex::process_start(std::process::id());
    ensure!(!helper_start.is_empty(), "Missing helper lifetime");
    let control = Socket::bind(
        directory.join(format!(
            "claude-control-{}-{helper_start}.sock",
            std::process::id()
        )),
        root,
        &start,
        &helper_start,
    )?;
    let external = Socket::bind(
        directory.join(format!("claude-{root}-{start}.sock")),
        root,
        &start,
        &helper_start,
    )?;
    let mut host = Host {
        identity: Identity {
            provider: Provider::Claude.to_string(),
            pid: root,
            process_start: start.clone(),
            session_id: bootstrap.session_id,
        },
        seq: 0,
        snapshot: None,
        healthy: None,
        pending: None,
        settled: None,
        hook: hooks.join(format!(
            "claude-native-{root}-{start}-{}-{helper_start}.json",
            std::process::id()
        )),
        hook_inode: None,
        observed: None,
        commands: None,
        deliveries: VecDeque::new(),
    };
    host.persist()?;
    // A session named at launch keeps its name; the mod never retitles it.
    let named = muxscope_protocol::process::command_line(root).is_some_and(|args| named(&args));
    println!(
        "{}",
        json!({"v":1,"control_socket":control.path,"identity":host.identity,"named":named})
    );
    std::io::stdout().flush()?;
    let executable = Executable::current()?;
    let mut health_deadline = Instant::now();
    loop {
        if Instant::now() >= health_deadline {
            if executable.replaced() || verify_helper(std::process::id(), root, &start).is_err() {
                host.invalidate();
                let _ = host.persist();
                return Ok(());
            }
            health_deadline = Instant::now() + Duration::from_secs(1);
        }
        if host.healthy.is_some() && !host.fresh() {
            host.invalidate();
            host.persist()?;
        }
        if host
            .pending
            .as_ref()
            .is_some_and(|p| Instant::now() >= p.deadline)
        {
            host.expire();
        }
        match control.listener.accept() {
            Ok((mut stream, _)) => {
                let result = (|| {
                    // macOS hands on the listener's nonblocking mode.
                    stream.set_nonblocking(false)?;
                    ensure!(peer(&stream)? == (root, uid()), "Control peer mismatch");
                    root_valid(root, &start)?;
                    let (path, body) = http(&mut stream)?;
                    host.control(&path, &body)
                })();
                respond_http(&mut stream, result);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => (),
            Err(e) => return Err(e.into()),
        }
        match external.listener.accept() {
            Ok((stream, _)) => {
                let _ = host.external(stream);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => (),
            Err(e) => return Err(e.into()),
        }
        wait_listeners(
            &control.listener,
            &external.listener,
            wake_deadline(&host, health_deadline),
        )?;
    }
}

/// The running muxscope binary, to notice an upgrade replacing it.
struct Executable {
    path: PathBuf,
    dev: u64,
    ino: u64,
}

impl Executable {
    fn current() -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let path = std::env::current_exe()?;
        // Inspect the running inode, not a replacement racing startup at path.
        let metadata = muxscope_protocol::process::program(std::process::id())
            .ok_or_else(|| std::io::Error::other("The running program is unknown"))?;
        Ok(Self {
            path,
            dev: metadata.dev(),
            ino: metadata.ino(),
        })
    }

    fn replaced(&self) -> bool {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(&self.path).is_ok_and(|metadata| {
            metadata.is_file()
                && metadata.len() > 0
                && metadata.mode() & 0o111 != 0
                && (metadata.dev(), metadata.ino()) != (self.dev, self.ino)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn executable_fixture(path: &Path) -> Executable {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        fs::write(path, b"test executable").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        let metadata = fs::metadata(path).unwrap();
        Executable {
            path: path.into(),
            dev: metadata.dev(),
            ino: metadata.ino(),
        }
    }

    #[test]
    fn upgrade_ignores_missing_empty_nonexecutable_and_directory_replacements() {
        use std::os::unix::fs::PermissionsExt;
        let directory = crate::test_support::tempdir().unwrap();
        let executable = executable_fixture(&directory.path().join("muxscope"));
        assert!(!executable.replaced());
        let _old = fs::File::open(&executable.path).unwrap();
        fs::remove_file(&executable.path).unwrap();
        assert!(!executable.replaced());
        fs::create_dir(&executable.path).unwrap();
        assert!(!executable.replaced());
        fs::remove_dir(&executable.path).unwrap();
        fs::write(&executable.path, b"").unwrap();
        fs::set_permissions(&executable.path, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(!executable.replaced());
        fs::write(&executable.path, b"not executable").unwrap();
        fs::set_permissions(&executable.path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(!executable.replaced());
        let replacement = executable.path.with_extension("new");
        executable_fixture(&replacement);
        fs::rename(replacement, &executable.path).unwrap();
        assert!(executable.replaced());
    }

    #[test]
    fn replaced_installation_keeps_its_path_identity() {
        let installed = Path::new("/home/user/.local/bin/muxscope");
        assert_eq!(installation(installed), installed);
        assert_eq!(
            installation(Path::new("/home/user/.local/bin/muxscope (deleted)")),
            installed
        );
        assert_ne!(
            installation(Path::new("/tmp/other/muxscope (deleted)")),
            installed
        );
    }

    fn host() -> Host {
        Host {
            identity: Identity {
                provider: Provider::Claude.to_string(),
                pid: 1,
                process_start: "1".into(),
                session_id: "session".into(),
            },
            seq: 0,
            snapshot: Some(Snapshot {
                v: 1,
                seq: 1,
                session_id: "session".into(),
                cwd: "/tmp".into(),
                state: State::Idle,
                can_submit: true,
                question: None,
                todos: None,
                todos_supported: false,
                tools: Vec::new(),
                shown: Vec::new(),
                usage: None,
                stopped: false,
                approval: None,
            }),
            healthy: Some(Instant::now()),
            pending: None,
            settled: None,
            hook: PathBuf::from("/unusable"),
            hook_inode: None,
            observed: None,
            commands: None,
            deliveries: VecDeque::new(),
        }
    }
    #[test]
    fn the_mods_command_list_is_read_only_and_follows_the_session() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut host = host();
        host.hook = dir.path().join("claude-native.json");
        let list = |session: &str| {
            json!({"v":1,"session_id":session,"commands":[
                {"name":"compact","description":"Free up context","source":"builtin"}
            ]})
            .to_string()
        };
        let read = |host: &Host| {
            let mut response = host.response();
            let request = External {
                v: 1,
                identity: host.identity.clone(),
                op: Operation::Commands,
            };
            assert!(host.operation(request, &mut response).unwrap().is_none());
            response
        };
        let response = read(&host);
        assert_eq!(response["supported"], false);
        assert!(response["commands"].is_null());
        assert!(host.control("/commands", list("other").as_bytes()).is_err());
        assert!(host.control("/commands", br#"{"v":1,"session_id":"session","commands":[{"name":"two words","source":"user"}]}"#).is_err());
        host.control("/commands", list("session").as_bytes())
            .unwrap();
        let response = read(&host);
        assert_eq!(response["supported"], true);
        assert_eq!(response["commands"][0]["name"], "compact");
        assert!(host.pending.is_none());
        // A stale Mod's list is not given out.
        host.healthy = Some(Instant::now() - FRESH);
        assert_eq!(read(&host)["supported"], false);
        // A new session drops the old one's list.
        host.healthy = Some(Instant::now());
        host.control("/state", br#"{"v":1,"seq":2,"session_id":"replacement","cwd":"/tmp","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[]}"#).unwrap();
        assert_eq!(read(&host)["supported"], false);
        host.control("/commands", list("replacement").as_bytes())
            .unwrap();
        assert_eq!(read(&host)["supported"], true);
    }
    #[test]
    fn heartbeats_keep_the_activity_time_until_the_state_changes() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut host = host();
        host.hook = dir.path().join("claude-native.json");
        let read = |host: &Host| -> HookState {
            serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap()
        };
        host.persist().unwrap();
        let first = read(&host);
        std::thread::sleep(Duration::from_millis(5));
        host.persist().unwrap();
        let beat = read(&host);
        assert_eq!(beat.updated_ms, first.updated_ms);
        assert!(beat.heartbeat_ms > first.heartbeat_ms);
        std::thread::sleep(Duration::from_millis(5));
        host.snapshot.as_mut().unwrap().state = State::Running;
        host.persist().unwrap();
        let changed = read(&host);
        assert_eq!(changed.state, State::Running);
        assert!(changed.updated_ms > first.updated_ms);
    }
    #[test]
    fn stale_state_never_allows_submission() {
        let mut host = host();
        assert!(host.ready());
        host.healthy = Some(Instant::now() - FRESH);
        assert!(!host.ready());
        host.invalidate();
        host.healthy = Some(Instant::now());
        assert!(!host.ready());
    }
    #[test]
    fn launch_names_are_read_from_options_only() {
        assert!(named(b"/bin/claude\0--name\0Gym refund\0"));
        assert!(named(b"claude\0-n\0x\0"));
        assert!(named(b"claude\0--name=x\0"));
        assert!(!named(b"claude\0--dangerously-skip-permissions\0"));
        assert!(!named(b"claude\0--\0--name\0"));
        assert!(!named(b"claude\0--named\0"));
    }
    #[test]
    fn unknown_state_and_idle_guard_fail_closed() {
        let mut host = host();
        host.snapshot.as_mut().unwrap().state = State::Unknown;
        assert!(!host.ready());
        host.snapshot.as_mut().unwrap().state = State::Running;
        let request = External {
            v: 1,
            identity: host.identity.clone(),
            op: Operation::Submit {
                text: "synthetic".into(),
                require_idle: true,
                naming: None,
            },
        };
        assert!(host.operation(request, &mut host.response()).is_err());
        assert!(host.pending.is_none());
    }
    #[test]
    fn a_prompt_tells_the_mod_how_it_names_the_session() {
        let host = host();
        let submit = |naming: Value| {
            let mut request = json!({"v":1,"identity":host.identity,"op":"submit",
                "text":"synthetic","require_idle":false});
            if !naming.is_null() {
                request["naming"] = naming;
            }
            serde_json::from_value::<External>(request)
                .map_err(anyhow::Error::from)
                .and_then(|request| host.operation(request, &mut host.response()))
        };
        assert_eq!(
            submit(Value::Null).unwrap().unwrap(),
            json!({"op":"submit","text":"synthetic","require_idle":false})
        );
        assert_eq!(submit(json!("none")).unwrap().unwrap()["naming"], "none");
        assert_eq!(
            submit(json!({"from":"Fix the login"})).unwrap().unwrap()["naming"],
            json!({"from":"Fix the login"})
        );
        assert!(submit(json!({"from":"  "})).is_err());
        assert!(submit(json!("other")).is_err());
        // A shared conversation's sender line names nothing.
        let shared = |naming: Value| {
            let mut request = json!({"v":1,"identity":host.identity,"op":"submit",
                "text":"Muxscope: from \"Ana\".\nBuy milk","require_idle":false});
            if !naming.is_null() {
                request["naming"] = naming;
            }
            let request: External = serde_json::from_value(request).unwrap();
            host.operation(request, &mut host.response())
                .unwrap()
                .unwrap()["naming"]
                .clone()
        };
        assert_eq!(shared(Value::Null), json!({"from":"Buy milk"}));
        assert_eq!(
            shared(json!({"from":"Muxscope: from \"Ana\".\nOat milk"})),
            json!({"from":"Oat milk"})
        );
        assert_eq!(shared(json!("none")), "none");
    }
    #[test]
    fn interrupt_needs_a_running_turn_without_a_question() {
        let mut host = host();
        let interrupt = |host: &Host| {
            let request = External {
                v: 1,
                identity: host.identity.clone(),
                op: Operation::Interrupt,
            };
            host.operation(request, &mut host.response())
        };
        assert!(interrupt(&host).is_err(), "idle");
        host.snapshot.as_mut().unwrap().state = State::Running;
        assert_eq!(interrupt(&host).unwrap(), Some(json!({"op":"interrupt"})));
        host.snapshot.as_mut().unwrap().state = State::Input;
        assert!(interrupt(&host).is_err(), "a question is open");
        host.snapshot.as_mut().unwrap().state = State::Approval;
        assert!(interrupt(&host).is_err(), "a permission dialog is open");
        host.snapshot.as_mut().unwrap().state = State::Running;
        host.healthy = None;
        assert!(interrupt(&host).is_err(), "stale");
    }
    #[test]
    fn the_owner_answers_only_the_open_dialog_the_mod_named() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut host = host();
        host.hook = dir.path().join("claude-native.json");
        let id = "c".repeat(32);
        let state = |approval: Value| {
            serde_json::to_vec(&json!({"v":1,"seq":2,"session_id":"session","cwd":"/tmp",
                "state":"approval","can_submit":false,"question":null,"todos":null,
                "todos_supported":false,"tools":[],"approval":approval}))
            .unwrap()
        };
        host.control(
            "/state",
            &state(json!({"id":id,"tool":"Bash","input":{"command":"rm -f x"},"reason":null})),
        )
        .unwrap();
        let mut inspected = host.response();
        host.operation(
            External {
                v: 1,
                identity: host.identity.clone(),
                op: Operation::Inspect,
            },
            &mut inspected,
        )
        .unwrap();
        assert_eq!(inspected["approval"]["tool"], "Bash");
        let approve = |host: &Host, approval_id: &str| {
            host.operation(
                External {
                    v: 1,
                    identity: host.identity.clone(),
                    op: Operation::Approve {
                        approval_id: approval_id.into(),
                        allow: true,
                    },
                },
                &mut host.response(),
            )
        };
        assert!(approve(&host, &"d".repeat(32)).is_err(), "a stale dialog");
        assert_eq!(
            approve(&host, &id).unwrap(),
            Some(json!({"op":"approve","approval_id":id,"allow":true}))
        );
        host.healthy = None;
        assert!(approve(&host, &id).is_err(), "stale state");
        // The Mod names only a dialog it holds, valid and while it reads as one.
        host.healthy = Some(Instant::now());
        for invalid in [
            json!({"id":"short","tool":"Bash","input":{},"reason":null}),
            json!({"id":id,"tool":"","input":{},"reason":null}),
            json!({"id":id,"tool":"Bash","input":{"command":"a\u{7}b"},"reason":null}),
        ] {
            assert!(host.control("/state", &state(invalid)).is_err());
        }
        let idle = br#"{"v":1,"seq":9,"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[],"approval":{"id":"cccccccccccccccccccccccccccccccc","tool":"Bash","input":{},"reason":null}}"#;
        assert!(host.control("/state", idle).is_err());
    }
    #[test]
    fn an_open_permission_dialog_reads_as_an_approval_that_takes_no_input() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut host = host();
        host.hook = dir.path().join("claude-native.json");
        host.control("/state", br#"{"v":1,"seq":2,"session_id":"session","cwd":"/tmp","state":"approval","can_submit":false,"question":null,"todos":null,"todos_supported":false,"tools":[]}"#).unwrap();
        assert!(!host.ready());
        let record: HookState = serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap();
        assert_eq!(record.state, State::Approval);
        assert_eq!(record.detail, "claude-native-approval");
    }
    #[test]
    fn subagent_calls_are_served_as_shown_lines_without_their_input() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut host = host();
        host.hook = dir.path().join("claude-native.json");
        let tools = |host: &Host| {
            let request = External {
                v: 1,
                identity: host.identity.clone(),
                op: Operation::Tools,
            };
            let mut response = host.response();
            assert_eq!(host.operation(request, &mut response).unwrap(), None);
            response["tools"].clone()
        };
        host.control("/state", br#"{"v":1,"seq":2,"session_id":"session","cwd":"/tmp","state":"running","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[{"tool":"Bash","input":{"command":"cargo test","description":"Run the tests"},"done":false},{"tool":"Read","input":{"file_path":"/tmp/notes.md"},"done":false}]}"#).unwrap();
        assert_eq!(
            tools(&host),
            json!([{"name":"Bash","detail":"cargo test"},{"name":"Read","detail":"/tmp/notes.md"}])
        );
        assert!(
            host.snapshot.as_ref().unwrap().tools.is_empty(),
            "inputs are dropped"
        );
        host.control("/state", br#"{"v":1,"seq":3,"session_id":"session","cwd":"/tmp","state":"running","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[{"tool":"Bash","input":{"command":"cargo test"},"done":true}]}"#).unwrap();
        assert_eq!(
            tools(&host),
            json!([{"name":"Bash","detail":"cargo test","done":true}])
        );
        // Only strings, bounded, at most four calls.
        assert!(host.control("/state", br#"{"v":1,"seq":4,"session_id":"session","cwd":"/tmp","state":"running","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[{"tool":"Bash","input":{"timeout":5},"done":false}]}"#).is_err());
        let five = (0..5)
            .map(|_| json!({"tool":"Read","input":{},"done":false}))
            .collect::<Vec<_>>();
        let state = json!({"v":1,"seq":5,"session_id":"session","cwd":"/tmp","state":"running","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":five});
        assert!(
            host.control("/state", &serde_json::to_vec(&state).unwrap())
                .is_err()
        );
        assert_eq!(
            tools(&host),
            json!([{"name":"Bash","detail":"cargo test","done":true}])
        );
        host.healthy = None;
        assert_eq!(tools(&host), json!([]), "stale");
    }
    #[test]
    fn usage_is_served_with_the_claude_configuration_it_counts_for() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut host = host();
        host.hook = dir.path().join("claude-native.json");
        let usage = |host: &Host| {
            let request = External {
                v: 1,
                identity: host.identity.clone(),
                op: Operation::Usage,
            };
            let mut response = host.response();
            assert_eq!(host.operation(request, &mut response).unwrap(), None);
            assert!(
                response["config"].is_null()
                    || response["config"]
                        .as_str()
                        .is_some_and(|config| config.starts_with('/'))
            );
            response["usage"].clone()
        };
        let state = |seq: u64, usage: Value| {
            serde_json::to_vec(&json!({"v":1,"seq":seq,"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[],"usage":usage})).unwrap()
        };
        // Before the Mod's first reading there is none.
        host.control("/state", &state(2, Value::Null)).unwrap();
        assert_eq!(usage(&host), Value::Null);
        let read = json!({"limits":[{"kind":"five_hour","used_percent":12.5,"resets_at":"2026-11-01T22:00:00Z"},{"kind":"seven_day","used_percent":60.0,"resets_at":null}],"limits_at_ms":1793556969290_i64,"cost_usd":4.25});
        host.control("/state", &state(3, read.clone())).unwrap();
        assert_eq!(usage(&host), read);
        // Bounded and finite; a refused update keeps the last reading.
        for bad in [
            json!({"limits":[{"kind":"","used_percent":1.0,"resets_at":null}],"limits_at_ms":null,"cost_usd":null}),
            json!({"limits":[{"kind":"five_hour","used_percent":1001.0,"resets_at":null}],"limits_at_ms":null,"cost_usd":null}),
            json!({"limits":[],"limits_at_ms":-1,"cost_usd":null}),
            json!({"limits":[],"limits_at_ms":null,"cost_usd":-0.5}),
            json!({"limits":(0..9).map(|_| json!({"kind":"five_hour","used_percent":1.0,"resets_at":null})).collect::<Vec<_>>(),"limits_at_ms":null,"cost_usd":null}),
        ] {
            assert!(host.control("/state", &state(4, bad)).is_err());
        }
        assert_eq!(usage(&host), read);
        host.healthy = None;
        assert_eq!(usage(&host), Value::Null, "stale");
    }
    #[test]
    fn inspection_tells_a_stop_from_the_terminal() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut host = host();
        host.hook = dir.path().join("claude-native.json");
        let stopped = |host: &Host| {
            let request = External {
                v: 1,
                identity: host.identity.clone(),
                op: Operation::Inspect,
            };
            let mut response = host.response();
            assert_eq!(host.operation(request, &mut response).unwrap(), None);
            response["stopped"].clone()
        };
        let state = |seq: u64, stopped: Option<bool>| {
            let mut state = json!({"v":1,"seq":seq,"session_id":"session","cwd":"/tmp","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[]});
            if let Some(stopped) = stopped {
                state["stopped"] = json!(stopped);
            }
            serde_json::to_vec(&state).unwrap()
        };
        host.control("/state", &state(2, Some(true))).unwrap();
        assert_eq!(stopped(&host), json!(true));
        host.control("/state", &state(3, None)).unwrap();
        assert_eq!(stopped(&host), json!(false));
        host.control("/state", &state(4, Some(true))).unwrap();
        host.healthy = None;
        assert_eq!(stopped(&host), json!(false), "stale");
    }
    #[test]
    fn malformed_state_is_atomic() {
        let mut host = host();
        assert!(host.control("/state", br#"{"v":1,"seq":2,"session_id":"replacement","cwd":"relative","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[]}"#).is_err());
        assert_eq!(host.identity.session_id, "session");
        assert_eq!(host.seq, 0);
        assert!(host.ready());
    }
    #[test]
    fn bounded_lines_reject_truncation_and_overflow() {
        assert!(read_line(&mut &b"1234\n"[..], 4).is_err());
        assert!(read_line(&mut &b"123"[..], 4).is_err());
        assert_eq!(read_line(&mut &b"123\n"[..], 4).unwrap(), b"123");
    }
    #[test]
    fn http_rejects_ambiguous_framing() {
        for header in [
            "Content-Length: 2\r\nContent-Length: 2",
            "Transfer-Encoding: chunked\r\nContent-Length: 2",
            "Content-Length: 262145",
        ] {
            let (mut client, mut server) = UnixStream::pair().unwrap();
            write!(client, "POST /state HTTP/1.1\r\n{header}\r\n\r\n{{}}").unwrap();
            assert!(http(&mut server).is_err());
        }
    }
    #[test]
    fn settlement_requires_dispatch_and_never_replays() {
        let mut host = host();
        let (stream, _client) = UnixStream::pair().unwrap();
        host.pending = Some(Pending {
            id: "0123456789abcdef0123456789abcdef".into(),
            session_id: "session".into(),
            command: Some(json!({"op":"submit","text":"synthetic"})),
            stream,
            deadline: Instant::now() + COMMAND_TIME,
            dispatched: false,
            queued: None,
            submit: false,
        });
        let accepted = br#"{"v":1,"id":"0123456789abcdef0123456789abcdef","session_id":"session","status":"accepted"}"#;
        assert!(host.control("/settle", accepted).is_err());
        host.pending.as_mut().unwrap().dispatched = true;
        host.pending.as_mut().unwrap().command = None;
        assert!(host.control("/settle", accepted).is_ok());
        assert!(host.pending.is_none());
        assert!(host.control("/settle", accepted).is_ok());
        assert!(host.pending.is_none());
        assert!(
            host.control(
                "/settle",
                br#"{"v":1,"id":"other","session_id":"session","status":"accepted"}"#
            )
            .is_err()
        );
    }
    #[test]
    fn an_accepted_prompt_names_its_fate_which_the_mod_reports_later() {
        use std::io::BufRead;
        let id = "0123456789abcdef0123456789abcdef";
        let mut host = host();
        let receipt = |host: &mut Host, id: &str, submit: bool| {
            let (stream, client) = UnixStream::pair().unwrap();
            host.pending = Some(Pending {
                id: id.into(),
                session_id: "session".into(),
                command: None,
                stream,
                deadline: Instant::now() + COMMAND_TIME,
                dispatched: true,
                queued: None,
                submit,
            });
            let settle = format!(
                r#"{{"v":1,"id":"{id}","session_id":"session","status":"accepted","delivery":"waiting"}}"#
            );
            host.control("/settle", settle.as_bytes()).unwrap();
            let mut line = String::new();
            std::io::BufReader::new(client)
                .read_line(&mut line)
                .unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        };
        let sent = receipt(&mut host, id, true);
        assert_eq!(
            (&sent["submitted"], &sent["prompt"], &sent["delivery"]),
            (&json!(true), &json!(id), &json!("waiting"))
        );
        // Only a text submission has a fate.
        let answered = receipt(&mut host, &"f".repeat(32), false);
        assert_eq!(
            (&answered["prompt"], &answered["delivery"]),
            (&Value::Null, &Value::Null)
        );
        let fates = |host: &Host| {
            let request = External {
                v: 1,
                identity: host.identity.clone(),
                op: Operation::Inspect,
            };
            let mut response = host.response();
            host.operation(request, &mut response).unwrap();
            response["deliveries"].clone()
        };
        assert_eq!(fates(&host), json!([]));
        let fate = |state: &str| {
            format!(r#"{{"v":1,"session_id":"session","id":"{id}","state":"{state}"}}"#)
        };
        host.control("/delivery", fate("read").as_bytes()).unwrap();
        host.control("/delivery", fate("dropped").as_bytes())
            .unwrap();
        assert_eq!(fates(&host), json!([{"id": id, "state": "dropped"}]));
        // Waiting is no fate; another session's or a malformed id is refused.
        assert!(
            host.control("/delivery", fate("waiting").as_bytes())
                .is_err()
        );
        assert!(
            host.control(
                "/delivery",
                fate("read").replace("\"session\"", "\"other\"").as_bytes()
            )
            .is_err()
        );
        assert!(
            host.control("/delivery", fate("read").replace(id, "ABC").as_bytes())
                .is_err()
        );
        for n in 0..MAX_FATES + 3 {
            let other = format!("{n:032x}");
            host.control("/delivery", fate("read").replace(id, &other).as_bytes())
                .unwrap();
        }
        assert_eq!(fates(&host).as_array().unwrap().len(), MAX_FATES);
        assert_eq!(
            fates(&host)[MAX_FATES - 1]["id"],
            format!("{:032x}", MAX_FATES + 2)
        );
    }
    #[test]
    fn expired_dispatch_cannot_be_accepted() {
        let mut host = host();
        let (stream, _client) = UnixStream::pair().unwrap();
        host.pending = Some(Pending {
            id: "0123456789abcdef0123456789abcdef".into(),
            session_id: "session".into(),
            command: None,
            stream,
            deadline: Instant::now() - Duration::from_secs(1),
            dispatched: true,
            queued: None,
            submit: false,
        });
        assert!(host.control("/settle", br#"{"v":1,"id":"0123456789abcdef0123456789abcdef","session_id":"session","status":"accepted"}"#).is_err());
        host.finish(Settlement::Uncertain, None);
        assert!(host.pending.is_none());
        assert!(matches!(host.settled, Some((_, _, Settlement::Uncertain))));
    }
    #[test]
    fn stale_identity_and_sequence_do_not_mutate() {
        let mut host = host();
        host.seq = 2;
        let mut identity = host.identity.clone();
        identity.session_id = "other".into();
        let request = External {
            v: 1,
            identity,
            op: Operation::Submit {
                text: "synthetic".into(),
                require_idle: false,
                naming: None,
            },
        };
        assert!(host.operation(request, &mut host.response()).is_err());
        assert!(host.control("/state", br#"{"v":1,"seq":2,"session_id":"replacement","cwd":"/tmp","state":"idle","can_submit":true,"question":null,"todos":null,"todos_supported":false,"tools":[]}"#).is_err());
        assert_eq!(host.identity.session_id, "session");
        assert!(host.pending.is_none());
        assert!(host.ready());
    }
    #[test]
    fn deadline_reader_bounds_silent_peer() {
        let (_client, mut server) = UnixStream::pair().unwrap();
        let mut reader = DeadlineReader {
            reader: &mut server,
            deadline: Instant::now() - Duration::from_millis(1),
        };
        assert_eq!(
            reader.read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::TimedOut
        );
    }
    struct SocketFixture {
        directory: PathBuf,
        path: PathBuf,
        owner: SocketOwner,
        listener: Option<UnixListener>,
    }
    impl SocketFixture {
        fn new() -> Self {
            let directory =
                std::env::temp_dir().join(format!("muxscope-bridge-test-{}", nonce().unwrap()));
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&directory)
                .unwrap();
            let path = directory.join("test.sock");
            let listener = UnixListener::bind(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            let meta = fs::symlink_metadata(&path).unwrap();
            Self {
                directory,
                path,
                owner: SocketOwner {
                    root: 42,
                    root_start: "77".into(),
                    helper: u32::MAX,
                    helper_start: "1".into(),
                    uid: uid(),
                    dev: meta.dev(),
                    ino: meta.ino(),
                },
                listener: Some(listener),
            }
        }
        fn provenance(&self) {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(self.path.with_extension("owner"))
                .unwrap();
            serde_json::to_writer(&mut file, &self.owner).unwrap();
        }
    }
    impl Drop for SocketFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
    #[test]
    fn recovery_requires_dead_lifetime_and_refused_socket() {
        let mut fixture = SocketFixture::new();
        fixture.provenance();
        assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
        assert!(fixture.path.exists());
        fixture.listener.take();
        // A fork elsewhere in the test binary can hold the listener until it execs.
        let deadline = Instant::now() + Duration::from_secs(2);
        while reclaim_socket(&fixture.path, 42, "77").is_err() {
            assert!(
                Instant::now() < deadline,
                "The closed socket was never reclaimed"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!fixture.path.exists());
        assert!(!fixture.path.with_extension("owner").exists());
    }
    #[test]
    fn recovery_rejects_live_helpers_and_replaced_inodes() {
        let mut fixture = SocketFixture::new();
        fixture.owner.helper = std::process::id();
        fixture.owner.helper_start = crate::codex::process_start(std::process::id());
        fixture.provenance();
        fixture.listener.take();
        assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
        assert!(fixture.path.exists());
        let mut replacement = SocketFixture::new();
        replacement.owner.ino = replacement.owner.ino.wrapping_add(1);
        replacement.provenance();
        replacement.listener.take();
        assert!(reclaim_socket(&replacement.path, 42, "77").is_err());
        assert!(replacement.path.exists());
    }
    #[test]
    fn recovery_rejects_wrong_root_unknown_owner_and_symlinks() {
        let mut fixture = SocketFixture::new();
        fixture.listener.take();
        assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
        fixture.provenance();
        assert!(reclaim_socket(&fixture.path, 43, "77").is_err());
        assert!(reclaim_socket(&fixture.path, 42, "78").is_err());
        fs::remove_file(fixture.path.with_extension("owner")).unwrap();
        std::os::unix::fs::symlink("/dev/null", fixture.path.with_extension("owner")).unwrap();
        assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
        assert!(fixture.path.exists());
    }
    #[test]
    fn helper_lifetime_distinguishes_pid_reuse_without_assuming_death() {
        let pid = std::process::id();
        let start = crate::codex::process_start(pid);
        assert!(!lifetime_gone(pid, &start).unwrap());
        assert!(lifetime_gone(pid, "0").unwrap());
        assert!(lifetime_gone(pid, "").is_err());
    }
    #[test]
    fn poll_never_dispatches_an_expired_queued_command() {
        let fixture = SocketFixture::new();
        let mut host = host();
        host.hook = fixture.directory.join("native.json");
        let (stream, mut client) = UnixStream::pair().unwrap();
        // macOS refuses socket options once the peer has closed.
        client.set_read_timeout(Some(IO_TIME)).unwrap();
        host.pending = Some(Pending {
            id: "0123456789abcdef0123456789abcdef".into(),
            session_id: "session".into(),
            command: Some(json!({"op":"submit","text":"synthetic"})),
            stream,
            deadline: Instant::now() - Duration::from_millis(1),
            dispatched: false,
            queued: None,
            submit: false,
        });
        let response = host
            .control("/poll", br#"{"v":1,"session_id":"session"}"#)
            .unwrap();
        assert!(response["command"].is_null());
        assert!(host.pending.is_none());
        assert!(matches!(host.settled, Some((_, _, Settlement::Rejected))));
        let receipt: Value =
            serde_json::from_slice(&read_line(&mut client, EXTERNAL_LIMIT).unwrap()).unwrap();
        assert_eq!(receipt["rejected"], true);
        assert_ne!(receipt["submitted"], true);
    }
    #[test]
    fn expired_busy_submit_is_accepted_only_by_one_new_native_enqueue_row() {
        let fixture = SocketFixture::new();
        let path = fixture.directory.join("transcript.jsonl");
        let row = |session: &str, operation: &str| {
            format!(
                "{}\n",
                json!({"type":"queue-operation","operation":operation,"sessionId":session})
            )
        };
        let before = row("session", "enqueue");
        let cases = [
            (row("session", "enqueue"), Settlement::Accepted),
            (
                format!("{}{}", row("session", "enqueue"), row("session", "dequeue")),
                Settlement::Accepted,
            ),
            // A concurrent local prompt makes attribution ambiguous.
            (
                format!("{}{}", row("session", "enqueue"), row("session", "enqueue")),
                Settlement::Uncertain,
            ),
            (row("session", "dequeue"), Settlement::Uncertain),
            (row("foreign", "enqueue"), Settlement::Uncertain),
            (String::new(), Settlement::Uncertain),
        ];
        for (appended, expected) in cases {
            // An enqueue row that predates the dispatch never proves acceptance.
            fs::write(&path, &before).unwrap();
            let queued = Queued {
                path: path.clone(),
                offset: before.len() as u64,
            };
            fs::write(&path, format!("{before}{appended}")).unwrap();
            let mut host = host();
            let (stream, mut client) = UnixStream::pair().unwrap();
            // macOS refuses socket options once the peer has closed.
            client.set_read_timeout(Some(IO_TIME)).unwrap();
            host.pending = Some(Pending {
                id: "0123456789abcdef0123456789abcdef".into(),
                session_id: "session".into(),
                command: None,
                stream,
                deadline: Instant::now() - Duration::from_millis(1),
                dispatched: true,
                queued: Some(queued),
                submit: false,
            });
            host.expire();
            assert!(host.pending.is_none());
            assert!(matches!(&host.settled, Some((_, _, status)) if *status == expected));
            let receipt: Value =
                serde_json::from_slice(&read_line(&mut client, EXTERNAL_LIMIT).unwrap()).unwrap();
            assert_eq!(
                receipt["submitted"] == true,
                expected == Settlement::Accepted
            );
        }
    }
    #[test]
    fn recovery_removes_proven_stale_orphan_and_allows_rebind() {
        let mut fixture = SocketFixture::new();
        fixture.provenance();
        fixture.listener.take();
        fs::remove_file(&fixture.path).unwrap();
        let socket = Socket::bind(
            fixture.path.clone(),
            42,
            "77",
            &crate::codex::process_start(std::process::id()),
        )
        .unwrap();
        assert!(socket.path.exists());
        assert!(socket.path.with_extension("owner").exists());
        drop(socket);
        assert!(!fixture.path.exists());
        assert!(!fixture.path.with_extension("owner").exists());
    }
    #[test]
    fn orphan_recovery_preserves_live_unknown_and_wrong_root_provenance() {
        let mut live = SocketFixture::new();
        live.owner.helper = std::process::id();
        live.owner.helper_start = crate::codex::process_start(std::process::id());
        live.provenance();
        live.listener.take();
        fs::remove_file(&live.path).unwrap();
        assert!(reclaim_socket(&live.path, 42, "77").is_err());
        assert!(live.path.with_extension("owner").exists());
        let mut stale = SocketFixture::new();
        stale.provenance();
        stale.listener.take();
        fs::remove_file(&stale.path).unwrap();
        assert!(reclaim_socket(&stale.path, 43, "77").is_err());
        assert!(stale.path.with_extension("owner").exists());
        fs::remove_file(stale.path.with_extension("owner")).unwrap();
        std::os::unix::fs::symlink(
            stale.directory.join("missing"),
            stale.path.with_extension("owner"),
        )
        .unwrap();
        assert!(reclaim_socket(&stale.path, 42, "77").is_err());
        assert!(
            fs::symlink_metadata(stale.path.with_extension("owner"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
    #[test]
    fn listener_wait_wakes_for_either_endpoint() {
        let control = SocketFixture::new();
        let external = SocketFixture::new();
        for path in [&control.path, &external.path] {
            let _connection = UnixStream::connect(path).unwrap();
            wait_listeners(
                control.listener.as_ref().unwrap(),
                external.listener.as_ref().unwrap(),
                Instant::now() + Duration::from_secs(1),
            )
            .unwrap();
            if path == &control.path {
                control.listener.as_ref().unwrap().accept().unwrap();
            } else {
                external.listener.as_ref().unwrap().accept().unwrap();
            }
        }
    }
    #[test]
    fn listener_deadline_tracks_pending_and_freshness_before_health() {
        let mut host = host();
        let health = Instant::now() + Duration::from_secs(20);
        assert_eq!(wake_deadline(&host, health), host.healthy.unwrap() + FRESH);
        let (stream, _client) = UnixStream::pair().unwrap();
        let expiry = Instant::now() + Duration::from_secs(1);
        host.pending = Some(Pending {
            id: "id".into(),
            session_id: "session".into(),
            command: None,
            stream,
            deadline: expiry,
            dispatched: true,
            queued: None,
            submit: false,
        });
        assert_eq!(wake_deadline(&host, health), expiry);
        let sooner = Instant::now();
        assert_eq!(wake_deadline(&host, sooner), sooner);
    }
    #[test]
    fn helper_shutdown_preserves_uncertain_effects_and_rejects_queued_work() {
        for dispatched in [false, true] {
            let mut host = host();
            let fixture = SocketFixture::new();
            host.hook = fixture.directory.join("native.json");
            let (stream, mut client) = UnixStream::pair().unwrap();
            host.pending = Some(Pending {
                id: "id".into(),
                session_id: "session".into(),
                command: None,
                stream,
                deadline: Instant::now() + COMMAND_TIME,
                dispatched,
                queued: None,
                submit: false,
            });
            host.invalidate();
            host.persist().unwrap();
            let marker: HookState = serde_json::from_slice(&fs::read(&host.hook).unwrap()).unwrap();
            assert_eq!(marker.state, State::Unknown);
            assert!(!host.ready());
            assert!(host.pending.is_none());
            let receipt: Value =
                serde_json::from_slice(&read_line(&mut client, EXTERNAL_LIMIT).unwrap()).unwrap();
            assert_eq!(receipt["rejected"], !dispatched);
            assert_ne!(receipt["submitted"], true);
        }
    }
    /// Waits until a closed socket refuses connections: a fork elsewhere in
    /// the test binary can hold its listener until it execs.
    fn closed(path: &Path) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !std::os::unix::net::UnixStream::connect(path)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::ConnectionRefused)
        {
            assert!(
                Instant::now() < deadline,
                "The closed socket kept accepting"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn companion_fixture(helper_matches: bool) -> (SocketFixture, PathBuf) {
        let mut fixture = SocketFixture::new();
        let external = fixture.directory.join("claude-42-77.sock");
        fs::rename(&fixture.path, &external).unwrap();
        fixture.path = external;
        fixture.provenance();
        fixture.listener.take();
        closed(&fixture.path);
        let control = fixture.directory.join(format!(
            "claude-control-{}-{}.sock",
            fixture.owner.helper, fixture.owner.helper_start
        ));
        let listener = UnixListener::bind(&control).unwrap();
        fs::set_permissions(&control, fs::Permissions::from_mode(0o600)).unwrap();
        let metadata = fs::symlink_metadata(&control).unwrap();
        let owner = SocketOwner {
            root: 42,
            root_start: "77".into(),
            helper: if helper_matches {
                fixture.owner.helper
            } else {
                std::process::id()
            },
            helper_start: fixture.owner.helper_start.clone(),
            uid: uid(),
            dev: metadata.dev(),
            ino: metadata.ino(),
        };
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(control.with_extension("owner"))
            .unwrap();
        serde_json::to_writer(&mut file, &owner).unwrap();
        drop(listener);
        closed(&control);
        (fixture, control)
    }
    #[test]
    fn external_recovery_reclaims_exact_dead_control_companion() {
        let (fixture, control) = companion_fixture(true);
        reclaim_socket(&fixture.path, 42, "77").unwrap();
        assert!(!fixture.path.exists());
        assert!(!fixture.path.with_extension("owner").exists());
        assert!(!control.exists());
        assert!(!control.with_extension("owner").exists());
    }
    #[test]
    fn companion_replacement_is_preserved_with_external_provenance() {
        let (fixture, control) = companion_fixture(false);
        assert!(reclaim_socket(&fixture.path, 42, "77").is_err());
        assert!(fixture.path.exists());
        assert!(fixture.path.with_extension("owner").exists());
        assert!(control.exists());
        assert!(control.with_extension("owner").exists());
    }
}
