//! A harness's native bridge: a helper its agent starts, which serves the
//! worker a private socket in `interactive/` and keeps a native status record
//! beside the hook records. What the helper and the worker both read: the
//! socket's directory and connect, the bridge's wire types, the native
//! records and their names, and the rule a helper's root meets.

use crate::status::HookRecord;
use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_protocol::State;

/// The states a native record's detail names, as `{id}-native-{state}`.
pub const STATES: [&str; 6] = ["running", "idle", "input", "approval", "limited", "unknown"];

/// Whether `key` names a process of this worker's own host: a sandbox's,
/// another person's or another worker's key (what the worker wraps around a
/// key it relays) does not, and a tools reload leaves its sessions alone.
pub fn local_key(key: &str) -> bool {
    vendetta_protocol::sandbox_identity(key).is_none()
        && vendetta_protocol::worker_identity(key).is_none()
        && vendetta_protocol::peer_identity(key).is_none()
}

#[cfg(test)]
mod local_key_tests {
    use super::local_key;
    use vendetta_protocol::{peer_key, process_key, sandbox_key, worker_key};

    #[test]
    fn only_a_hosts_own_keys_are_local() {
        let own = process_key("boot", "claude", 7, "1");
        assert!(local_key(&own));
        assert!(!local_key(&sandbox_key("box", &own).unwrap()));
        assert!(!local_key(&peer_key("ana", &own).unwrap()));
        assert!(!local_key(&worker_key("0123456789abcdef", &own).unwrap()));
    }
}

/// The start of the name of every native record harness `id`'s helpers of
/// root `root`, started at `start`, keep: `{id}-native-{root}-{start}-`,
/// then `{helper}-{helper_start}.json`.
pub fn record_prefix(id: &str, root: u32, start: &str) -> String {
    format!("{id}-native-{root}-{start}-")
}

/// A native record's detail for `state`, one of [`STATES`].
pub fn detail(id: &str, state: &str) -> String {
    format!("{id}-native-{state}")
}

/// How a native record's detail begins once a turn failed; its cause may follow.
pub const FAILED: &str = "Agent error";

/// Whether `detail` is one harness `id`'s native record may have.
pub fn is_detail(id: &str, detail: &str) -> bool {
    STATES.iter().any(|state| detail == self::detail(id, state))
        || detail
            .strip_prefix(FAILED)
            .is_some_and(|cause| cause.is_empty() || cause.starts_with(" · "))
}

pub use vendetta_protocol::relayed::{
    Approval, Delivery, MAX_APPROVAL_ARGUMENTS, MAX_APPROVAL_BYTES, MAX_APPROVALS, Subagent,
    SubagentStatus,
};
pub use vendetta_protocol::{
    Blocker, Dialog, DialogAnswer, DialogChoice, DialogKey, DialogOption, FieldText,
    MAX_DIALOG_PICKS,
};

/// A prompt a bridge saw its harness store, by the command id it was sent under: as this row of
/// the session, and which of the row's prompts.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct StoredRow {
    pub id: String,
    pub row: String,
    pub part: u32,
}

/// A permission dialog as its bridge saw it end by the owner's answer.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct DialogEnd {
    /// The call that asked, by the harness's own id.
    pub call: String,
    pub tool: String,
    pub allowed: bool,
    pub at_ms: i64,
    /// A subagent's call, which the session's transcript does not have.
    #[serde(default)]
    pub subagent: bool,
    /// Whether it is known that the owner answered, not a rule beside another dialog.
    #[serde(default)]
    pub owner: bool,
}

/// The newest model switch a bridge ran for Vendetta, by the command id it was
/// sent under.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ModelSwitch {
    pub id: String,
    pub running: bool,
    /// The last one that took, by the name chosen, while the agent runs on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took: Option<String>,
}

/// What an agent's screen says of it that no event does (`screen_prompts`):
/// idle at its prompt with nothing running, or still running and what.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenStatus {
    pub idle: bool,
    pub detail: String,
    /// It summarizes its conversation to make room; never while `idle`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compacting: bool,
}

/// The next thing an interrupt types, read off the agent's screen.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "step", rename_all = "snake_case", deny_unknown_fields)]
pub enum InterruptStep {
    /// A key by its name: `escape`, `down`, `k`.
    Key { key: String },
    /// A command typed into its prompt and submitted.
    Submit { text: String },
    /// Nothing runs any more.
    Done,
    /// It cannot be stopped from here, and why.
    Stuck { reason: String },
}

/// A terminal's screen by its cells, and the column and row of its cursor
/// while that shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Drawn {
    /// Each row's text, without the blanks at its end that show nothing.
    pub rows: Vec<Vec<Run>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<(u16, u16)>,
}

/// Text of a row on one background, dim or not.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub text: String,
    /// `0` to `15`, the terminal's own palette, or `#rrggbb`; absent, the
    /// terminal's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dim: bool,
}

/// Where text typed into an agent's prompt is, read off its screen.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Typed {
    /// Still in its prompt, unsent.
    InPrompt,
    /// Taken, waiting behind the running turn: how many queued rows could
    /// be it, as a narrow pane cuts each short. One more than before it was
    /// typed is it.
    Queued { rows: u32 },
    /// Taken as the newest prompt.
    Submitted,
    /// Nowhere on the screen.
    Absent,
    /// A command it took, its answer not drawn yet.
    Answering,
    /// A command it took and refused, as it says why.
    Rejected(String),
}

/// What has the keys of an agent's terminal, read off its cells.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Holds {
    /// Its prompt, with nothing in it: a paste goes there.
    Empty,
    /// Its prompt, with all of the text asked about in it, unsent, and nothing
    /// else.
    Text,
    /// Its prompt, with something else in it; a `command`'s list takes Esc, and
    /// one that `starts` the text asked about, by so many characters of it, may
    /// be what is left of that.
    Draft { command: bool, starts: usize },
    /// A permission prompt, which only the terminal answers.
    Approval,
    /// Anything else it shows: a menu, a question, a list.
    View(Blocker),
}

/// The account's rate-limit windows as Claude's responses reported them, each
/// as of when its value last changed, and what the session has cost so far.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
pub struct Usage {
    pub limits: Vec<RateLimit>,
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<crate::usage::ContextUse>,
}
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct RateLimit {
    /// `five_hour`, `seven_day`, or a gateway's `spend_limit`.
    pub kind: String,
    /// Past 100 on an exceeded spend limit.
    pub used_percent: f64,
    /// ISO 8601.
    pub resets_at: Option<String>,
    /// When its value last changed; unknown for one Claude had before the
    /// Mod loaded.
    pub at_ms: Option<i64>,
}
impl Usage {
    pub fn valid(&self) -> bool {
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
            && self
                .context
                .as_ref()
                .is_none_or(|context| context.window.is_none_or(|window| window > 0))
    }
}
/// The model a session's next prompt runs on, as its harness shows it, and the
/// effort; none where the harness sends none or does not tell.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Running {
    pub model: String,
    pub effort: Option<String>,
}
impl Running {
    /// Completes what the session's records say, which name no effort between a
    /// switch and the reply after it. A record's own effort stands.
    pub fn complete(self, model: &mut crate::usage::Model) {
        if model.effort.is_none() && (model.name == self.model || model.id == self.model) {
            model.effort = self.effort;
        }
    }
}
/// The most subagents a session's state lists.
pub const MAX_SUBAGENTS: usize = 16;

/// Text without the sign a Mod puts before a message whose slash is no command, for a harness that
/// takes no slash from it.
pub fn unmarked(text: &str) -> &str {
    text.strip_prefix('\u{2060}')
        .filter(|rest| rest.starts_with('/'))
        .unwrap_or(text)
}
/// How a prompt names its session: not at all (a manager's brief or team
/// update), or from this text, the owner's request, rather than the prompt.
/// Left out, the Mod names a fresh session from its first prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Naming {
    None,
    From(String),
}

/// A native record: the status the worker reads, and the last known state an
/// `unknown` one stands in for, so the next helper of the same root carries its time.
#[derive(Serialize, Deserialize)]
pub struct NativeRecord {
    #[serde(flatten)]
    pub hook: HookRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known: Option<Known>,
    /// Written by a helper an upgrade replaced, as it exits: the state its Mod
    /// last reported stands for the next helper of its root until that one
    /// reports ([`NativeRecord::handing_over`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replaced: bool,
    /// The first session any helper of this root served: another than the
    /// record's says the root had more than one conversation, which the one
    /// record it keeps does not.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub first_session: String,
    /// The session, idle, keeps an older Mod than is installed: Claude did not reload it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outdated: bool,
}

/// How long a replaced helper's last state stands from its last write: as
/// long as a live helper's record stays fresh.
pub const HANDOVER: Duration = Duration::from_secs(5);

impl NativeRecord {
    /// The record at `path`, a file of this user's no larger than any record.
    pub fn read(path: &Path) -> Option<Self> {
        let meta = fs::symlink_metadata(path).ok()?;
        if !meta.is_file()
            || meta.uid() != vendetta_protocol_rt::process::uid()
            || meta.len() > 64 * 1024
        {
            return None;
        }
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }
    /// A known state a replaced helper, or a keeper, left at most [`HANDOVER`] before `now_ms`.
    pub fn handing_over(&self, now_ms: i64) -> bool {
        // One without a terminal goes on without its keeper, however that ended.
        (self.replaced || self.hook.headless)
            && self.hook.state != State::Unknown
            && now_ms
                .checked_sub(self.hook.heartbeat_ms)
                .is_some_and(|age| (0..=HANDOVER.as_millis() as i64).contains(&age))
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
pub struct Known {
    pub state: State,
    pub question: bool,
}

/// The records earlier helpers of harness `id`'s root left in `dir`, other than `own`,
/// with whether that helper is gone.
pub fn earlier_records(
    dir: &Path,
    id: &str,
    root: u32,
    start: &str,
    own: &Path,
) -> Vec<(PathBuf, bool)> {
    let prefix = record_prefix(id, root, start);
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
            if !meta.is_file() || meta.uid() != vendetta_protocol_rt::process::uid() {
                return None;
            }
            let gone = vendetta_protocol_rt::process::process_start(helper) != helper_start;
            Some((path, gone))
        })
        .collect()
}

/// The sessions the native records of harness `id`'s root are of: the first
/// it had, and each record's.
pub fn sessions_of(dir: &Path, id: &str, root: u32, start: &str) -> BTreeSet<String> {
    earlier_records(dir, id, root, start, Path::new(""))
        .iter()
        .filter_map(|(path, _)| NativeRecord::read(path))
        .filter(|record| {
            let hook = &record.hook;
            hook.provider == id && hook.pid == root && hook.process_start == start
        })
        .flat_map(|record| [record.first_session, record.hook.session_id])
        .filter(|session| !session.is_empty())
        .collect()
}

/// The root a helper serves: `pid`, started at `start`, this user's, and
/// the harness's agent by `is_root` (its name and arguments).
pub fn verify_root(pid: u32, start: &str, is_root: impl Fn(&str, &[u8]) -> bool) -> Result<()> {
    ensure!(
        pid > 1 && !start.is_empty() && vendetta_protocol_rt::process::process_start(pid) == start,
        "Stale native root"
    );
    ensure!(
        vendetta_protocol_rt::process::owner(pid) == Some(vendetta_protocol_rt::process::uid()),
        "Native root owner mismatch"
    );
    let (_, name) = vendetta_protocol_rt::process::info(pid).context("Missing native root")?;
    let args = vendetta_protocol_rt::process::command_line(pid)
        .context("Missing native root arguments")?;
    ensure!(is_root(&name, &args), "Not the harness's root");
    Ok(())
}
/// Where keepers of agents without a terminal keep the pipes they hold them by.
pub fn keep_directory() -> PathBuf {
    vendetta_protocol_rt::records_directory().join("keep")
}

/// The pipe `root` reads as its input, when a keeper made it: it runs without a terminal.
pub fn kept_input(root: u32) -> Option<PathBuf> {
    let input = vendetta_protocol_rt::process::descriptor(root, 0)?;
    let folder = fs::canonicalize(keep_directory()).ok()?;
    (input.parent() == Some(&folder) && input.extension().is_some_and(|end| end == "in"))
        .then_some(input)
}

/// What a keeper notes of its root, beside the pipes it holds it by: for the next keeper, and for
/// the worker once both are gone. Ids and states, never anyone's words. Whoever keeps the root
/// holds the lock of the file beside it that ends in `.lock`.
#[derive(Clone, Serialize, Deserialize)]
pub struct Kept {
    pub provider: String,
    pub pid: u32,
    pub start: String,
    pub session: String,
    /// It is in a turn.
    pub running: bool,
    /// The messages it has and has not read, by command id.
    pub unread: Vec<String>,
    /// The rows its messages were stored as, newest last: the log may ask only once both are gone.
    #[serde(default)]
    pub rows: Vec<StoredRow>,
    /// A line on its way to it may not be whole.
    pub half: bool,
    /// What its keeper's parts know of it.
    #[serde(default)]
    pub parts: serde_json::Value,
}

impl Kept {
    /// Every one a keeper noted, by its file.
    pub fn all() -> Vec<(PathBuf, Self)> {
        let files = fs::read_dir(keep_directory()).into_iter().flatten();
        files
            .flatten()
            .map(|file| file.path())
            .filter(|path| path.extension().is_some_and(|kind| kind == "json"))
            .filter_map(|path| {
                let kept = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
                Some((path, kept))
            })
            .collect()
    }
    /// What is noted of the process `pid` started at `start`.
    pub fn of(pid: u32, start: &str) -> Option<Self> {
        Self::all()
            .into_iter()
            .map(|(_, kept)| kept)
            .find(|kept| kept.pid == pid && kept.start == start)
    }
    pub fn runs(&self) -> bool {
        // One without a start says nothing of which process it was.
        !self.start.is_empty()
            && vendetta_protocol_rt::process::process_start(self.pid) == self.start
            && !vendetta_protocol_rt::process::zombie(self.pid)
    }
}

/// The lock of what is kept at `path`, any of its files: none while a keeper has it.
pub fn keep_lock(path: &Path) -> Option<fs::File> {
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path.with_extension("lock"))
        .ok()?;
    file.try_lock().is_ok().then_some(file)
}

/// Removes what is kept at `path`, any of its files, a note half written too; its lock is held for
/// that, and goes last.
pub fn clear_kept(path: &Path) {
    let own = |path: &Path| {
        path.file_name()?
            .to_str()?
            .split('.')
            .next()
            .map(str::to_owned)
    };
    let name = own(path);
    let files = path.parent().and_then(|folder| fs::read_dir(folder).ok());
    for file in files
        .into_iter()
        .flatten()
        .flatten()
        .map(|file| file.path())
    {
        if own(&file) == name && file.extension().is_none_or(|kind| kind != "lock") {
            let _ = fs::remove_file(file);
        }
    }
    let _ = fs::remove_file(path.with_extension("lock"));
}

/// Removes the pipes of keepers that ended before they noted anything, unless an agent reads them.
pub fn clear_unnoted() {
    let files = fs::read_dir(keep_directory()).into_iter().flatten();
    for path in files.flatten().map(|file| file.path()) {
        let is_pipe = path
            .extension()
            .is_some_and(|kind| kind == "in" || kind == "out");
        // A keeper has the lock before it makes them.
        if !is_pipe || path.with_extension("json").exists() {
            continue;
        }
        let Some(_lock) = keep_lock(&path) else {
            continue;
        };
        // It may have noted something, and ended, since.
        if !path.with_extension("json").exists() && !is_read(&path.with_extension("in")) {
            clear_kept(&path);
        }
    }
}

/// Whether anything has the pipe `path` open to read it. In doubt, yes.
pub fn is_read(path: &Path) -> bool {
    let opened = fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path);
    match opened {
        Ok(_) => true,
        Err(error) => {
            error.raw_os_error() != Some(libc::ENXIO)
                && error.kind() != std::io::ErrorKind::NotFound
        }
    }
}

/// Whether a keeper started `root`, which reads and writes its pipes, whatever became of the keeper
/// and its record. Something `root` runs may have its input, never its output too; and `root` may
/// write that by another descriptor than its standard output.
pub fn is_kept(root: u32) -> bool {
    kept_input(root).is_some_and(|input| {
        vendetta_protocol_rt::process::open_files(root).contains(&input.with_extension("out"))
    })
}

/// `helper` is this user's and holds `input`, the pipe its root reads ([`kept_input`]).
pub fn verify_keeper(helper: u32, input: &Path) -> Result<()> {
    ensure!(
        vendetta_protocol_rt::process::owner(helper) == Some(vendetta_protocol_rt::process::uid()),
        "Keeper owner mismatch"
    );
    ensure!(
        vendetta_protocol_rt::process::open_files(helper)
            .iter()
            .any(|open| open == input),
        "Not the root's keeper"
    );
    Ok(())
}

/// `helper` is a direct child of `root` and this user's.
pub fn verify_child(helper: u32, root: u32) -> Result<()> {
    let parent = vendetta_protocol_rt::process::info(helper)
        .map(|(parent, _)| parent)
        .context("Missing process parent")?;
    ensure!(
        helper != root && parent == root,
        "Invalid native helper parent"
    );
    ensure!(
        vendetta_protocol_rt::process::owner(helper) == Some(vendetta_protocol_rt::process::uid()),
        "Helper owner mismatch"
    );
    Ok(())
}

/// The most bytes a Unix socket's path holds, without its NUL.
pub const MAX_SOCKET_PATH: usize = if cfg!(target_os = "macos") { 103 } else { 107 };

/// The longest name a native bridge gives a socket in [`directory`]: a
/// helper's control socket, `{id}-control-{pid}-{start}.sock`, for a harness
/// id of up to 8 bytes, and a pid and start of the most digits.
pub const LONGEST_SOCKET_NAME: usize =
    8 + "-control-".len() + PID_DIGITS + "-".len() + START_DIGITS + ".sock".len();

/// The most digits of a pid and of a process's start: clock ticks on Linux; on macOS
/// pids end at 99999 and a start is microseconds since the epoch.
const PID_DIGITS: usize = if cfg!(target_os = "macos") { 5 } else { 7 };
const START_DIGITS: usize = if cfg!(target_os = "macos") { 16 } else { 20 };

/// `directory` can hold the native bridges' sockets: its path, a slash, and
/// the longest socket name fit a Unix socket's path.
pub fn check_directory(directory: &Path) -> Result<()> {
    let length = directory.as_os_str().len() + 1 + LONGEST_SOCKET_NAME;
    ensure!(
        length <= MAX_SOCKET_PATH,
        "The state folder is too long for native bridges' sockets: {} makes their paths {length} bytes, past the {MAX_SOCKET_PATH} a Unix socket path holds. Set XDG_STATE_HOME to a folder at most {} bytes long",
        directory.display(),
        MAX_SOCKET_PATH
            .saturating_sub(1 + LONGEST_SOCKET_NAME)
            .saturating_sub("/vendetta/interactive".len()),
    );
    Ok(())
}

/// What native helpers that could not run said, one line each, in the state
/// directory: the worker reads it on, as a helper's own errors reach no one.
pub const FAILURES: &str = "native-failures.log";

/// The most the failures file holds before it starts over.
const MAX_FAILURES: u64 = 64 * 1024;

/// Appends a helper of harness `id`'s fatal `error` to [`FAILURES`] in
/// `state`; best effort.
pub fn record_failure(state: &Path, id: &str, error: &str) {
    use std::io::Write;
    let path = state.join(FAILURES);
    let full = fs::metadata(&path).is_ok_and(|meta| meta.len() >= MAX_FAILURES);
    let line = format!(
        "{} {id} helper {}: {}\n",
        chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        std::process::id(),
        error.replace(['\n', '\r'], " ")
    );
    let _ = fs::create_dir_all(state);
    let _ = fs::OpenOptions::new()
        .create(true)
        .append(!full)
        .write(true)
        .truncate(full)
        .open(&path)
        .and_then(|mut file| file.write_all(line.as_bytes()));
}

/// The directory of the native bridges' private sockets.
pub fn directory() -> Result<PathBuf> {
    let state = vendetta_protocol_rt::dirs::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            vendetta_protocol_rt::dirs::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".local/state"))
        })
        .ok_or_else(|| anyhow!("Native interaction state directory is unavailable"))?;
    ensure!(
        state.is_absolute(),
        "Native interaction state directory must be absolute"
    );
    Ok(state.join("vendetta/interactive"))
}

/// The `vendetta` skill line added to every root session's system prompt.
/// Keep in step with `plugins/harness-claude/integrations/hooks/register.js`
/// and `plugins/harness-omp/integrations/omp.ts`.
pub const OWNER_NOTE: &str = "The owner may follow and answer this session away from this terminal, from their phone or another host, through Vendetta (its app, web client, Telegram, or Discord). Read the `vendetta` skill before sending them an image, asking them a question, building a page, setting an alert or timer, or scheduling a follow-up.";

/// What a root session's system prompt gets from Vendetta: [`OWNER_NOTE`],
/// followed by the workflows that apply to it, when any do.
pub fn system_prompt(workflows: &str) -> String {
    let workflows = workflows.trim();
    if workflows.is_empty() {
        OWNER_NOTE.to_owned()
    } else {
        format!("{OWNER_NOTE}\n\n{workflows}")
    }
}

/// What a harness's integration tells an agent of the broken links in its
/// final reply, as it begins; the integrations' own copies match it
/// (plugins/harness-claude/integrations/hooks/bridge.js, plugins/harness-omp/integrations/omp.ts).
pub const LINKS_NOTICE: &str = "Vendetta: these links in your reply open nothing:";

/// What this repository's development hooks (scripts/dev-hooks/check.py) tell
/// an agent ending its turn with its own edits uncommitted, as it begins.
pub const COMMIT_NOTICE: &str = "Vendetta: uncommitted changes you made:";

/// Whether `text` sends a final reply back: one of the notices above.
pub fn sends_back(text: &str) -> bool {
    text.contains(LINKS_NOTICE) || text.contains(COMMIT_NOTICE)
}

/// What the agent is told of the broken `vendetta://` links in its reply, to
/// fix before its turn ends.
pub fn links_notice(unresolved: &[(String, String)]) -> String {
    let mut text = format!("{LINKS_NOTICE}\n");
    for (link, reason) in unresolved {
        text.push_str(&format!("- {link}: {reason}\n"));
    }
    text.push_str(
        "Copy the right ones from what `vendetta agent list`, `messages`, `team`, or `vendetta diff list` print, \
         or drop them, then end your turn with your whole reply again: only your last message reaches the owner.",
    );
    text
}

/// What the agent is told when a `vendetta.toml` it wrote does not check.
pub fn project_file_notice(path: &str, error: &str) -> String {
    format!(
        "Vendetta: {path} does not check: {error}\n\
         Fix it before you commit and push it: Vendetta reads it from the default branch, and an invalid one changes nothing."
    )
}

/// Calls the worker's `method` with `arguments`, bounding both connect and call
/// inside `timeout` via [`vendetta_protocol_rt::deadline::by`].
fn call_worker(
    label: &str,
    method: &str,
    arguments: serde_json::Value,
    timeout: std::time::Duration,
) -> anyhow::Result<serde_json::Value> {
    vendetta_protocol_rt::deadline::by(std::time::Instant::now() + timeout, || {
        let socket = vendetta_protocol_rt::socket_path()?;
        let client = vendetta_protocol_rt::Client::connect(&socket, label)?;
        client.call_timeout(method, arguments, timeout)
    })
}

/// Calls the worker's `check_links` on `text` (bounded at 256 KiB and 3 s).
/// Any failure returns an empty `unresolved` list so the reply passes through.
fn call_check_links(text: &str) -> serde_json::Value {
    let mut end = text.len().min(256 * 1024);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    call_worker(
        "check-links",
        "check_links",
        serde_json::json!({ "text": &text[..end] }),
        std::time::Duration::from_secs(3),
    )
    .unwrap_or_else(|_| serde_json::json!({ "unresolved": [] }))
}

/// Calls the worker's `check_project_file` on `path` (bounded at 3 s).
/// Any failure returns a null `error` so the check stays silent.
fn call_check_project(path: &str) -> serde_json::Value {
    call_worker(
        "check-project",
        "check_project_file",
        serde_json::json!({ "path": path }),
        std::time::Duration::from_secs(3),
    )
    .unwrap_or_else(|_| serde_json::json!({ "path": path, "error": null }))
}

/// Reads the owner's composed workflows for `key` (or the calling agent when
/// `None`) from the worker, bounded at 3 s; `None` when the worker cannot answer.
pub fn agent_instructions(key: Option<&str>) -> Option<String> {
    let args = match key {
        Some(key) => serde_json::json!({ "key": key }),
        None => serde_json::json!({}),
    };
    let answer = call_worker(
        "workflows",
        "agent_instructions",
        args,
        std::time::Duration::from_secs(3),
    )
    .ok()?;
    answer["text"].as_str().map(str::to_owned)
}

/// The `vendetta://` links in `reply` that open nothing, as the worker finds
/// them; bounded at 3 s, and any failure passes the reply through.
pub fn broken_links(reply: &str) -> Vec<(String, String)> {
    if !reply.to_ascii_lowercase().contains("vendetta://") {
        return Vec::new();
    }
    call_check_links(reply)["unresolved"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some((
                item["link"].as_str()?.to_owned(),
                item["reason"].as_str()?.to_owned(),
            ))
        })
        .take(32)
        .collect()
}

/// Why the `vendetta.toml` at `path` does not check, as the worker checks one;
/// bounded at 3 s, and any failure stays silent.
pub fn project_file_error(path: &str) -> Option<String> {
    let answer = call_check_project(path);
    let error = answer["error"].as_str().filter(|error| !error.is_empty())?;
    Some(error.chars().take(4000).collect())
}

/// `check-project PATH`, run by a harness's integration after its agent
/// writes a `vendetta.toml`: the worker's `check_project_file` answer on
/// stdout, `{path, error}`. Without a worker, nothing is said.
pub fn check_project(path: &str) -> anyhow::Result<()> {
    println!("{}", call_check_project(path));
    Ok(())
}

/// `workflows`, run by a harness's integration as it composes a root
/// session's system prompt: the worker's `agent_instructions` for the
/// calling agent on stdout, else `{"error": ...}`, and its last text stands.
pub fn workflows() -> anyhow::Result<()> {
    let answer = vendetta_protocol_rt::socket_path()
        .and_then(|socket| vendetta_protocol_rt::Client::connect(&socket, "workflows"))
        .and_then(|client| {
            client.call_timeout(
                "agent_instructions",
                serde_json::json!({}),
                std::time::Duration::from_secs(3),
            )
        })
        .unwrap_or_else(|error| serde_json::json!({ "error": format!("{error:#}") }));
    println!("{answer}");
    Ok(())
}

/// `check-links`, run by a harness's integration on a final reply before its
/// turn ends: the reply's text on stdin, the worker's `check_links` answer
/// on stdout. Without a worker, nothing is broken.
pub fn check_links() -> anyhow::Result<()> {
    use std::io::Read;
    let mut text = String::new();
    std::io::stdin()
        .take(256 * 1024)
        .read_to_string(&mut text)?;
    println!("{}", call_check_links(&text));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_tells_a_state_or_a_failed_turn() {
        for told in ["x-native-idle", "Agent error", "Agent error · no network"] {
            assert!(is_detail("x", told), "{told}");
        }
        for told in [
            "y-native-idle",
            "x-native-",
            "Agent errors",
            "Turn complete",
        ] {
            assert!(!is_detail("x", told), "{told}");
        }
    }

    #[test]
    fn what_runs_completes_only_the_same_model_without_an_effort() {
        let shown = |name: &str, effort: Option<&str>| {
            let mut model = crate::usage::model("claude-sonnet-5-6", None);
            model.name = name.into();
            model.effort = effort.map(Into::into);
            let running = Running {
                model: "Sonnet 5.6".into(),
                effort: Some("high".into()),
            };
            running.complete(&mut model);
            model.effort
        };
        assert_eq!(shown("Sonnet 5.6", None).as_deref(), Some("high"));
        assert_eq!(shown("Sonnet 5.6", Some("low")).as_deref(), Some("low"));
        assert_eq!(shown("Opus 5.6", None), None);
    }

    #[test]
    fn a_state_folder_too_long_for_the_longest_socket_is_refused_naming_the_limit() {
        // The folder, a slash, and the longest name: exactly the limit fits.
        let fits = MAX_SOCKET_PATH - 1 - LONGEST_SOCKET_NAME;
        let folder = |length: usize| PathBuf::from(format!("/{}", "a".repeat(length - 1)));
        check_directory(&folder(fits)).unwrap();
        let error = check_directory(&folder(fits + 1)).unwrap_err().to_string();
        assert!(error.contains(&MAX_SOCKET_PATH.to_string()), "{error}");
        assert!(error.contains("XDG_STATE_HOME"), "{error}");
        // The longest name the Claude helper binds is within the bound.
        let (pid, start) = ("9".repeat(PID_DIGITS), "9".repeat(START_DIGITS));
        let control = format!("claude-control-{pid}-{start}.sock");
        assert!(control.len() <= LONGEST_SOCKET_NAME);
    }

    #[test]
    fn the_longest_socket_path_is_what_this_system_binds() {
        let folder = tempfile::tempdir().unwrap();
        let bind = |length: usize| {
            let name = "s".repeat(length - folder.path().as_os_str().len() - 1);
            std::os::unix::net::UnixListener::bind(folder.path().join(name))
        };
        bind(MAX_SOCKET_PATH).unwrap();
        assert!(bind(MAX_SOCKET_PATH + 1).is_err());
    }

    #[test]
    fn a_helpers_failure_is_kept_one_line_each_and_starts_over_when_full() {
        let state = tempfile::tempdir().unwrap();
        record_failure(state.path(), "claude", "path must be shorter\nthan SUN_LEN");
        record_failure(state.path(), "claude", "second");
        let text = fs::read_to_string(state.path().join(FAILURES)).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(
            lines[0].contains(" claude helper ")
                && lines[0].ends_with("path must be shorter than SUN_LEN")
        );
        fs::write(
            state.path().join(FAILURES),
            "x".repeat(MAX_FAILURES as usize),
        )
        .unwrap();
        record_failure(state.path(), "claude", "after");
        let text = fs::read_to_string(state.path().join(FAILURES)).unwrap();
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.trim_end().ends_with("after"));
    }

    #[test]
    fn records_and_details_are_named_for_their_harness() {
        assert_eq!(record_prefix("claude", 7, "99"), "claude-native-7-99-");
        assert_eq!(detail("claude", "idle"), "claude-native-idle");
    }

    #[test]
    fn an_approval_is_one_dialog_of_bounded_lines() {
        let approval = || Approval {
            id: "0123456789abcdef0123456789abcdef".into(),
            tool: "Bash".into(),
            input: [("command".to_owned(), "ls".to_owned())].into(),
            full: [("command".to_owned(), "ls\n-la".to_owned())].into(),
            whole: true,
            plan: Some("# Plan\n\n- Go".into()),
            reason: None,
            agent: Some("Review the diff".into()),
            terminal: true,
            typed: None,
            call: None,
            always: None,
            words: false,
        };
        assert!(approval().validate().is_ok());
        for agent in ["", "two\nlines"] {
            let mut bad = approval();
            bad.agent = Some(agent.into());
            assert!(bad.validate().is_err());
        }
        for plan in [
            " \n".to_owned(),
            "x".repeat(vendetta_protocol::relayed::MAX_PLAN_BYTES + 1),
        ] {
            let mut bad = approval();
            bad.plan = Some(plan);
            assert!(bad.validate().is_err());
        }
        let mut bad = approval();
        bad.id = "not-an-id".into();
        assert!(bad.validate().is_err());
        let mut bad = approval();
        bad.input.insert("line".into(), "two\nlines".into());
        assert!(bad.validate().is_err());
        let mut other = approval();
        other.full.insert("to".into(), "Ana\n\tand Bo".into());
        assert!(other.validate().is_ok());
        for (name, text) in [
            ("", "text".to_owned()),
            ("two\nlines", "text".to_owned()),
            ("bell", "\u{7}".to_owned()),
            ("long", "x".repeat(MAX_APPROVAL_BYTES)),
        ] {
            let mut bad = approval();
            bad.full.insert(name.into(), text);
            assert!(bad.validate().is_err(), "{name:?}");
        }
        let mut bad = approval();
        for index in 0..MAX_APPROVAL_ARGUMENTS {
            bad.full.insert(format!("argument {index}"), "text".into());
        }
        assert!(bad.validate().is_err());
    }

    #[test]
    fn usage_is_figures_in_range() {
        let usage = |used_percent: f64, cost_usd: Option<f64>| Usage {
            limits: vec![RateLimit {
                kind: "five_hour".into(),
                used_percent,
                resets_at: None,
                at_ms: Some(1),
            }],
            cost_usd,
            context: None,
        };
        assert!(usage(42.0, Some(0.5)).valid());
        assert!(!usage(f64::NAN, None).valid());
        assert!(!usage(1001.0, None).valid());
        assert!(!usage(1.0, Some(-1.0)).valid());
    }

    #[test]
    fn naming_reads_as_the_mod_sends_it() {
        assert_eq!(
            serde_json::to_value(Naming::From("Fix it".into())).unwrap(),
            serde_json::json!({"from": "Fix it"})
        );
        assert_eq!(
            serde_json::from_value::<Naming>(serde_json::json!("none")).unwrap(),
            Naming::None
        );
    }

    #[test]
    fn only_a_replaced_helpers_recent_known_state_hands_over() {
        let record = |state, replaced, heartbeat_ms| NativeRecord {
            hook: serde_json::from_value(serde_json::json!({
                "provider": "claude", "pid": 1, "process_start": "1", "session_id": "s",
                "state": state, "detail": "claude-native-idle", "updated_ms": 1,
                "heartbeat_ms": heartbeat_ms,
            }))
            .unwrap(),
            known: None,
            replaced,
            first_session: String::new(),
            outdated: false,
        };
        let limit = HANDOVER.as_millis() as i64;
        assert!(record("idle", true, 1_000).handing_over(1_000 + limit));
        assert!(record("running", true, 1_000).handing_over(1_000));
        assert!(!record("idle", true, 1_000).handing_over(1_001 + limit));
        assert!(!record("idle", false, 1_000).handing_over(1_000));
        assert!(!record("unknown", true, 1_000).handing_over(1_000));
        // Written ahead of the reader's clock is no age.
        assert!(!record("idle", true, 2_000).handing_over(1_000));
        // Only a replaced record carries the mark.
        let plain = serde_json::to_value(record("idle", false, 1)).unwrap();
        assert!(plain.get("replaced").is_none());
        let marked = serde_json::to_vec(&record("idle", true, 1)).unwrap();
        assert!(
            serde_json::from_slice::<NativeRecord>(&marked)
                .unwrap()
                .replaced
        );
    }
}

#[cfg(test)]
mod keep_tests {
    use super::*;

    #[test]
    fn pipes_nobody_noted_go_once_neither_a_keeper_nor_an_agent_has_them() {
        let folder = tempfile::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("keep-unnoted");
        instance.set_var("XDG_STATE_HOME", folder.path().join("state"));
        instance.set_var("XDG_RUNTIME_DIR", folder.path().join("run"));
        let _entered = instance.enter();
        let keep = keep_directory();
        fs::create_dir_all(&keep).unwrap();
        let input = keep.join("one.in");
        let name = std::ffi::CString::new(input.to_str().unwrap()).unwrap();
        // SAFETY: a path that ends in a zero.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let left = || fs::read_dir(&keep).unwrap().count();
        let lock = keep_lock(&input).unwrap();
        clear_unnoted();
        assert_eq!(left(), 2, "its keeper starts");
        drop(lock);
        let agent = fs::File::options()
            .read(true)
            .write(true)
            .open(&input)
            .unwrap();
        clear_unnoted();
        assert_eq!(left(), 2, "an agent reads it");
        drop(agent);
        fs::write(keep.join("one.json"), "{}").unwrap();
        clear_unnoted();
        assert_eq!(left(), 3, "noted");
        fs::rename(keep.join("one.json"), keep.join("one.71.4.tmp")).unwrap();
        clear_unnoted();
        assert_eq!(left(), 0);
    }

    #[test]
    fn a_note_without_a_start_is_of_no_process_that_runs() {
        let gone = Kept {
            provider: "claude".into(),
            pid: u32::MAX,
            start: String::new(),
            session: "one".into(),
            running: false,
            unread: Vec::new(),
            rows: Vec::new(),
            half: false,
            parts: serde_json::Value::Null,
        };
        assert!(!gone.runs());
    }
}
