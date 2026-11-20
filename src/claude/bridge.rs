//! Private Claude Mod transport. Sensitive snapshots and commands never leave memory.
use crate::{
    agents::discovery::State, agents::interactive::TodoSnapshot, agents::prompts::Delivery,
    agents::providers::commands::Reported, agents::transcripts::ToolCall,
};
use anyhow::{Context, Result, bail, ensure};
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
use vendetta_harness::status::HookRecord;
use vendetta_protocol::{Answer, Provider, Question};

const FRESH: Duration = Duration::from_secs(5);
/// How often a helper removes records its root's gone helpers left.
const PRUNE_EVERY: Duration = Duration::from_secs(60);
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
// What the Mod sends. A Mod outlives the helper that started with it: Claude
// reloads a changed Mod only between turns, and an upgrade replaces the helper
// at once, so this build reads a Mod from the release before or after it. A
// field this build does not know is ignored, and a part of a snapshot it cannot
// read is left out; what it reads is checked as ever.
#[derive(Deserialize)]
struct Bootstrap {
    v: u8,
    session_id: String,
    cwd: String,
}
/// A snapshot as it arrives: the session's state, and parts read one by one.
#[derive(Deserialize)]
struct WireSnapshot {
    v: u8,
    seq: u64,
    session_id: String,
    cwd: String,
    state: State,
    can_submit: bool,
    #[serde(default)]
    question: Option<Value>,
    #[serde(default)]
    todos: Option<Value>,
    #[serde(default)]
    todos_supported: bool,
    #[serde(default)]
    tools: Option<Value>,
    #[serde(default)]
    usage: Option<Value>,
    #[serde(default)]
    stopped: bool,
    #[serde(default)]
    approval: Option<Value>,
}
/// A part of a snapshot in this build's shape, or left out.
fn part<T: serde::de::DeserializeOwned>(value: Option<Value>) -> Option<T> {
    value
        .filter(|value| !value.is_null())
        .and_then(|value| serde_json::from_value(value).ok())
}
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
    shown: Vec<ToolCall>,
    /// What Claude's status line reads, once the Mod has a reading.
    usage: Option<Usage>,
    /// Escape in the terminal stopped the session, and nobody has typed
    /// there since: Claude drops the Mod's prompts.
    stopped: bool,
    /// The main loop's permission dialog open now, which the owner can answer
    /// from Vendetta.
    approval: Option<Approval>,
}
impl Snapshot {
    fn read(bytes: &[u8]) -> Result<Self> {
        let wire: WireSnapshot = serde_json::from_slice(bytes)?;
        Ok(Self {
            v: wire.v,
            seq: wire.seq,
            session_id: wire.session_id,
            cwd: wire.cwd,
            state: wire.state,
            can_submit: wire.can_submit,
            question: part(wire.question),
            todos: part(wire.todos),
            todos_supported: wire.todos_supported,
            tools: part(wire.tools).unwrap_or_default(),
            shown: Vec::new(),
            usage: part(wire.usage),
            stopped: wire.stopped,
            approval: part(wire.approval),
        })
    }
}
/// A permission dialog as the Mod describes it: which call asks, the first
/// line of each string field of its input, and why Claude asks.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub(crate) struct Approval {
    pub(crate) id: String,
    pub(super) tool: String,
    pub(super) input: std::collections::BTreeMap<String, String>,
    /// The command, or an edit's text and replacement, a write's content,
    /// whole as far as the Mod clips them, for the owner deciding.
    #[serde(default)]
    pub(super) full: std::collections::BTreeMap<String, String>,
    pub(super) reason: Option<String>,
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
            self.full.iter().all(|(key, value)| {
                matches!(
                    key.as_str(),
                    "command" | "old_string" | "new_string" | "content"
                ) && value.chars().count() <= 2000
                    && !value
                        .chars()
                        .any(|c| c.is_control() && c != '\n' && c != '\t')
            }),
            "Invalid approval text"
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
/// The account's rate-limit windows as Claude's responses reported them, each
/// as of when its value last changed, and what the session has cost so far.
#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Usage {
    pub(crate) limits: Vec<RateLimit>,
    pub(crate) cost_usd: Option<f64>,
}
#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct RateLimit {
    /// `five_hour`, `seven_day`, or a gateway's `spend_limit`.
    pub(crate) kind: String,
    /// Past 100 on an exceeded spend limit.
    pub(crate) used_percent: f64,
    /// ISO 8601.
    pub(crate) resets_at: Option<String>,
    /// When its value last changed; unknown for one Claude had before the
    /// Mod loaded.
    pub(crate) at_ms: Option<i64>,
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
                    && limit.at_ms.is_none_or(|at| at >= 0)
            })
            && self
                .cost_usd
                .is_none_or(|cost| cost.is_finite() && cost >= 0.0)
    }
}
/// A subagent's call as the Mod sends it: the tool and the first line of each
/// string field of its input, which the shown line picks from.
#[derive(Deserialize)]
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
        let (name, detail) =
            crate::agents::providers::tool_call(&self.tool, &Value::Object(self.input));
        ToolCall {
            name,
            detail,
            done: self.done,
        }
    }
}
/// The session's slash commands as the Mod reads them from `$.command.list()`.
#[derive(Deserialize)]
struct CommandList {
    v: u8,
    session_id: String,
    commands: Vec<Reported>,
}
#[derive(Deserialize)]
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
        let path = crate::agents::providers::resolve_session_file(
            vendetta_protocol::Provider::Claude,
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
    vendetta_protocol::process::uid()
}
fn parent(pid: u32) -> Result<u32> {
    vendetta_protocol::process::info(pid)
        .map(|(parent, _)| parent)
        .context("Missing process parent")
}
fn root_valid(pid: u32, start: &str) -> Result<()> {
    ensure!(
        pid > 1 && !start.is_empty() && crate::agents::discovery::process_start(pid) == start,
        "Stale Claude root"
    );
    ensure!(
        vendetta_protocol::process::owner(pid) == Some(uid()),
        "Claude owner mismatch"
    );
    let (_, name) = vendetta_protocol::process::info(pid).context("Missing Claude root")?;
    let args = vendetta_protocol::process::command_line(pid).context("Missing Claude arguments")?;
    ensure!(
        crate::agents::providers::detect::harness(&name, &args)
            .is_some_and(|harness| harness.capabilities.has_mod),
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
/// Exact direct child only; descendants and other installed Vendetta copies are not trusted.
pub(crate) fn verify_helper(helper: u32, root: u32, start: &str) -> Result<()> {
    root_valid(root, start)?;
    let helper_start = crate::agents::discovery::process_start(helper);
    ensure!(!helper_start.is_empty(), "Missing helper lifetime");
    ensure!(
        helper != root && parent(helper)? == root,
        "Invalid Claude helper parent"
    );
    ensure!(
        vendetta_protocol::process::owner(helper) == Some(uid()),
        "Helper owner mismatch"
    );
    let ours = vendetta_protocol::process::program(std::process::id())
        .context("Missing own executable")?;
    let theirs =
        vendetta_protocol::process::program(helper).context("Missing helper executable")?;
    let path = |pid| vendetta_protocol::process::executable(pid).context("Missing executable path");
    // Reinstalling replaces the binary at the same path; long-lived workers and
    // restarted helpers then run different inodes of the same installation.
    ensure!(
        (ours.dev() == theirs.dev() && ours.ino() == theirs.ino())
            || installation(&path(std::process::id())?) == installation(&path(helper)?),
        "Helper executable mismatch"
    );
    ensure!(
        crate::agents::discovery::process_start(helper) == helper_start,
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

/// A native record: the status the worker reads, and the last known state an
/// `unknown` one stands in for, so the next helper of the same root carries its time.
#[derive(Serialize, Deserialize)]
struct NativeRecord {
    #[serde(flatten)]
    hook: HookRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    known: Option<Known>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Known {
    state: State,
    question: bool,
}

/// The records earlier helpers of this root left in `dir`, other than `own`,
/// with whether that helper is gone.
fn earlier_records(dir: &Path, root: u32, start: &str, own: &Path) -> Vec<(PathBuf, bool)> {
    let prefix = format!("claude-native-{root}-{start}-");
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            let (helper, helper_start) = name
                .strip_prefix(&prefix)?
                .strip_suffix(".json")?
                .split_once('-')?;
            let helper: u32 = helper.parse().ok()?;
            if path == own || helper_start.is_empty() {
                return None;
            }
            let meta = fs::symlink_metadata(&path).ok()?;
            if !meta.is_file() || meta.uid() != uid() {
                return None;
            }
            let gone = crate::agents::discovery::process_start(helper) != helper_start;
            Some((path, gone))
        })
        .collect()
}

/// The last known state, its question, session, and time an earlier helper of
/// this root recorded: a new helper is no activity.
fn carried(
    records: &[(PathBuf, bool)],
    root: u32,
    start: &str,
) -> Option<(State, bool, String, i64)> {
    records
        .iter()
        .filter_map(|(path, _)| {
            let meta = fs::symlink_metadata(path).ok()?;
            if !meta.is_file() || meta.len() > 64 * 1024 {
                return None;
            }
            let record: NativeRecord = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
            let hook = &record.hook;
            if hook.provider != Provider::Claude || hook.pid != root || hook.process_start != start
            {
                return None;
            }
            Some(record)
        })
        .max_by_key(|record| record.hook.heartbeat_ms)
        .and_then(|record| {
            let known = match record.hook.state {
                State::Unknown => record.known?,
                state => Known {
                    state,
                    question: record.hook.question_pending.unwrap_or(false),
                },
            };
            Some((
                known.state,
                known.question,
                record.hook.session_id,
                record.hook.updated_ms,
            ))
        })
}

/// What a Claude's Mod last knew once every record of its process has gone
/// stale.
pub(crate) struct Stale {
    pub(crate) session_id: String,
    pub(crate) state: State,
    pub(crate) question: bool,
}

/// The last known state of the root `root` started at `start`, when none of
/// its records is fresh; `None` while one is, or none knows a state.
pub(crate) fn stale(root: u32, start: &str) -> Option<Stale> {
    stale_in(&crate::agents::hooks::directory(), root, start)
}

fn stale_in(dir: &Path, root: u32, start: &str) -> Option<Stale> {
    let mut newest: Option<NativeRecord> = None;
    for (path, _) in earlier_records(dir, root, start, Path::new("")) {
        let Some(record) = fs::symlink_metadata(&path)
            .ok()
            .filter(|meta| meta.is_file() && meta.len() <= 64 * 1024)
            .and_then(|_| fs::read(&path).ok())
            .and_then(|raw| serde_json::from_slice::<NativeRecord>(&raw).ok())
        else {
            continue;
        };
        let hook = &record.hook;
        if hook.provider != Provider::Claude || hook.pid != root || hook.process_start != start {
            continue;
        }
        if record_fresh(&path, hook) != Some(false) {
            return None;
        }
        if newest
            .as_ref()
            .is_none_or(|newest| hook.heartbeat_ms > newest.hook.heartbeat_ms)
        {
            newest = Some(record);
        }
    }
    let record = newest?;
    let known = match record.hook.state {
        State::Unknown => record.known?,
        state => Known {
            state,
            question: record.hook.question_pending.unwrap_or(false),
        },
    };
    Some(Stale {
        session_id: record.hook.session_id,
        state: known.state,
        question: known.question,
    })
}

/// Removes the records of this root's helpers that are gone; bounded to one root.
fn prune(records: &[(PathBuf, bool)]) {
    for (path, gone) in records {
        if *gone {
            let _ = fs::remove_file(path);
        }
    }
}

/// Native markers remain after helper death so classic Stop cannot resurrect Idle.
pub(crate) fn record_fresh(path: &Path, hook: &HookRecord) -> Option<bool> {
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
            !helper_start.is_empty()
                && crate::agents::discovery::process_start(helper) == helper_start,
            "Stale helper lifetime"
        );
        verify_helper(helper, hook.pid, &hook.process_start)?;
        ensure!(
            crate::agents::discovery::process_start(helper) == helper_start,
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
    vendetta_protocol::process::peer(stream).context("Missing peer identity")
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
    let actual = vendetta_protocol::process::process_start(pid);
    if actual.is_empty() {
        ensure!(
            !vendetta_protocol::process::alive(pid),
            "Unknown helper lifetime"
        );
        return Ok(true);
    }
    Ok(actual != start || vendetta_protocol::process::zombie(pid))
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
        match crate::agents::interactive::connect(path, Instant::now() + IO_TIME) {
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
        // Unknown (a restarting helper or a stale Mod) is no activity: it keeps the
        // last known state's time, and so does that state seen again.
        let updated_ms = match &self.observed {
            Some((.., at)) if state == State::Unknown => *at,
            Some((was, asked, session, at))
                if *was == state && *asked == question && *session == self.identity.session_id =>
            {
                *at
            }
            _ => now,
        };
        let known = self
            .observed
            .as_ref()
            .filter(|(was, _, session, _)| {
                *was != State::Unknown && *session == self.identity.session_id
            })
            .map(|(was, asked, ..)| Known {
                state: *was,
                question: *asked,
            });
        let hook = HookRecord {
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
            stale: false,
        };
        let known = if state == State::Unknown {
            known
        } else {
            Some(Known { state, question })
        };
        let record = NativeRecord { hook, known };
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
        if state != State::Unknown || self.observed.is_none() {
            self.observed = Some((
                state,
                question,
                self.identity.session_id.clone(),
                updated_ms,
            ));
        }
        Ok(())
    }
    fn control(&mut self, path: &str, bytes: &[u8]) -> Result<Value> {
        if self.healthy.is_some() && !self.fresh() {
            self.invalidate();
        }
        match path {
            "/state" => {
                let mut snapshot = Snapshot::read(bytes)?;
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
                    None if vendetta_protocol::sharing::read_sender(&text).is_some() => Some(
                        Naming::From(vendetta_protocol::sharing::without_sender(&text).to_owned()),
                    ),
                    Some(Naming::From(from)) => Some(Naming::From(
                        vendetta_protocol::sharing::without_sender(&from).to_owned(),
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
    let start = crate::agents::discovery::process_start(root);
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
    let directory = crate::agents::interactive::directory()?;
    private_dir(&directory)?;
    let hooks = crate::agents::hooks::directory();
    private_dir(&hooks)?;
    let helper_start = crate::agents::discovery::process_start(std::process::id());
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
    let earlier = earlier_records(&hooks, root, &start, &host.hook);
    host.observed = carried(&earlier, root, &start);
    host.persist()?;
    prune(&earlier);
    let mut prune_deadline = Instant::now() + PRUNE_EVERY;
    // A session named at launch keeps its name; the mod never retitles it.
    let named = vendetta_protocol::process::command_line(root).is_some_and(|args| named(&args));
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
            // A helper this one replaced may still have been exiting at start.
            if Instant::now() >= prune_deadline {
                prune(&earlier_records(&hooks, root, &start, &host.hook));
                prune_deadline = Instant::now() + PRUNE_EVERY;
            }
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

/// The running vendetta binary, to notice an upgrade replacing it.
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
        let metadata = vendetta_protocol::process::program(std::process::id())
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
mod tests;
