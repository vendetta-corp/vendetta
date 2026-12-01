//! A harness's native bridge: a helper its agent starts, which serves the
//! worker a private socket in `interactive/` and keeps a native status record
//! beside the hook records. What the helper and the worker both read: the
//! socket's directory and connect, the bridge's wire types, the native
//! records and their names, and the rule a helper's root meets.

use crate::status::HookRecord;
use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::{Path, PathBuf},
    time::Instant,
};
use vendetta_protocol::State;

/// The states a native record's detail names, as `{id}-native-{state}`.
pub const STATES: [&str; 6] = ["running", "idle", "input", "approval", "limited", "unknown"];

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

/// What became of a prompt after its settlement, as the helper saw it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    Waiting,
    Read,
    Dropped,
    /// The owner withdrew it while it was still held: it never reached the agent.
    Cancelled,
}

/// A permission dialog as the Mod describes it: which call asks, the first
/// line of each string field of its input, and why Claude asks.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Approval {
    pub id: String,
    pub tool: String,
    pub input: std::collections::BTreeMap<String, String>,
    /// The command, or an edit's text and replacement, a write's content,
    /// whole as far as the Mod clips them, for the owner deciding.
    #[serde(default)]
    pub full: std::collections::BTreeMap<String, String>,
    pub reason: Option<String>,
}
impl Approval {
    pub fn validate(&self) -> Result<()> {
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
pub use vendetta_protocol::{Dialog, DialogAnswer, DialogChoice, DialogKey, DialogOption};
/// The account's rate-limit windows as Claude's responses reported them, each
/// as of when its value last changed, and what the session has cost so far.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Usage {
    pub limits: Vec<RateLimit>,
    pub cost_usd: Option<f64>,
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
    }
}
/// The most subagents a session's state lists.
pub const MAX_SUBAGENTS: usize = 16;
/// A subagent its session lists as working, as the apps show it: what it was
/// asked, its type and model, when it started, and what it is doing. Display
/// only: no state reads it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Subagent {
    pub id: String,
    /// Its task, as the call that started it described it.
    pub description: String,
    pub status: SubagentStatus,
    /// Its agent type, such as `Explore`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<i64>,
    /// What its harness says it is doing now, when that differs from its task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    /// Its calls in flight, oldest first, or with none open its newest, done.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<crate::wire::ToolCall>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStatus {
    Pending,
    Running,
    /// Waiting on a permission dialog or its parent.
    Waiting,
}
impl Subagent {
    pub fn valid(&self) -> bool {
        let short = |text: &Option<String>| {
            text.as_ref()
                .is_none_or(|text| !text.is_empty() && text.len() <= 256)
        };
        !self.id.is_empty()
            && self.id.len() <= 128
            && !self.description.is_empty()
            && self.description.len() <= 1024
            && short(&self.kind)
            && short(&self.name)
            && short(&self.model)
            && self
                .activity
                .as_ref()
                .is_none_or(|text| !text.is_empty() && text.len() <= 1024)
            && self.started_ms.is_none_or(|at| at > 0)
            && self.tools.len() <= 4
            && self.tools.iter().all(|tool| {
                !tool.name.is_empty()
                    && tool.name.len() <= 256
                    && tool
                        .detail
                        .as_ref()
                        .is_none_or(|detail| detail.len() <= 1024)
            })
    }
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
            if !meta.is_file() || meta.uid() != vendetta_protocol::process::uid() {
                return None;
            }
            let gone = vendetta_protocol::process::process_start(helper) != helper_start;
            Some((path, gone))
        })
        .collect()
}

/// The root a helper serves: `pid`, started at `start`, this user's, and
/// the harness's agent by `is_root` (its name and arguments).
pub fn verify_root(pid: u32, start: &str, is_root: impl Fn(&str, &[u8]) -> bool) -> Result<()> {
    ensure!(
        pid > 1 && !start.is_empty() && vendetta_protocol::process::process_start(pid) == start,
        "Stale native root"
    );
    ensure!(
        vendetta_protocol::process::owner(pid) == Some(vendetta_protocol::process::uid()),
        "Native root owner mismatch"
    );
    let (_, name) = vendetta_protocol::process::info(pid).context("Missing native root")?;
    let args =
        vendetta_protocol::process::command_line(pid).context("Missing native root arguments")?;
    ensure!(is_root(&name, &args), "Not the harness's root");
    Ok(())
}
/// `helper` is a direct child of `root` and this user's.
pub fn verify_child(helper: u32, root: u32) -> Result<()> {
    let parent = vendetta_protocol::process::info(helper)
        .map(|(parent, _)| parent)
        .context("Missing process parent")?;
    ensure!(
        helper != root && parent == root,
        "Invalid native helper parent"
    );
    ensure!(
        vendetta_protocol::process::owner(helper) == Some(vendetta_protocol::process::uid()),
        "Helper owner mismatch"
    );
    Ok(())
}

/// The most bytes a Unix socket's path holds, without its NUL.
pub const MAX_SOCKET_PATH: usize = 107;

/// The longest name a native bridge gives a socket in [`directory`]: a
/// helper's control socket, `{id}-control-{pid}-{start}.sock`, for a harness
/// id of up to 8 bytes, a 7-digit pid, and a 20-digit start.
pub const LONGEST_SOCKET_NAME: usize = 8 + "-control-".len() + 7 + "-".len() + 20 + ".sock".len();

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
    let state = vendetta_protocol::dirs::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            vendetta_protocol::dirs::var_os("HOME")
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

// AF_UNIX can block indefinitely when its listener backlog is full. On Linux,
// retry a nonblocking connect under the same deadline as the request and reply.
#[cfg(target_os = "linux")]
pub fn connect(path: &Path, deadline: Instant) -> io::Result<UnixStream> {
    use std::os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    };
    #[repr(C)]
    struct Address {
        family: u16,
        path: [u8; 108],
    }
    unsafe extern "C" {
        fn socket(domain: i32, kind: i32, protocol: i32) -> i32;
        #[link_name = "connect"]
        fn socket_connect(fd: i32, address: *const std::ffi::c_void, length: u32) -> i32;
    }
    let bytes = path.as_os_str().as_bytes();
    if bytes.contains(&0) || bytes.len() >= 108 {
        return Err(io::Error::other("Invalid native socket path"));
    }
    let mut address = Address {
        family: 1,
        path: [0; 108],
    };
    address.path[..bytes.len()].copy_from_slice(bytes);
    loop {
        remaining(deadline)?;
        // AF_UNIX | SOCK_STREAM, with atomic CLOEXEC and nonblocking creation.
        let fd = unsafe { socket(1, 1 | 0x800 | 0x80000, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // The newly created descriptor has one owner, including on every error path.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let connected = unsafe {
            socket_connect(
                fd.as_raw_fd(),
                (&address as *const Address).cast(),
                (2 + bytes.len() + 1) as u32,
            )
        };
        if connected == 0 {
            let stream = UnixStream::from(fd);
            stream.set_nonblocking(false)?;
            return Ok(stream);
        }
        let error = io::Error::last_os_error();
        if !matches!(error.raw_os_error(), Some(4 | 11)) {
            return Err(error);
        }
        drop(fd);
        std::thread::sleep(remaining(deadline)?.min(std::time::Duration::from_millis(10)));
    }
}

#[cfg(not(target_os = "linux"))]
pub fn connect(path: &Path, _: Instant) -> io::Result<UnixStream> {
    UnixStream::connect(path)
}

#[cfg(target_os = "linux")]
fn remaining(deadline: Instant) -> io::Result<std::time::Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "Native protocol deadline"))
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

/// `check-project PATH`, run by a harness's integration after its agent
/// writes a `vendetta.toml`: the worker's `check_project_file` answer on
/// stdout, `{path, error}`. Without a worker, nothing is said.
pub fn check_project(path: &str) -> anyhow::Result<()> {
    let answer = vendetta_protocol::socket_path()
        .and_then(|socket| vendetta_protocol::Client::connect(&socket, "check-project"))
        .and_then(|client| {
            client.call_timeout(
                "check_project_file",
                serde_json::json!({ "path": path }),
                std::time::Duration::from_secs(3),
            )
        })
        .unwrap_or_else(|_| serde_json::json!({ "path": path, "error": null }));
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
    let answer = vendetta_protocol::socket_path()
        .and_then(|socket| vendetta_protocol::Client::connect(&socket, "check-links"))
        .and_then(|client| {
            client.call_timeout(
                "check_links",
                serde_json::json!({ "text": text }),
                std::time::Duration::from_secs(3),
            )
        })
        .unwrap_or_else(|_| serde_json::json!({ "unresolved": [] }));
    println!("{answer}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_folder_too_long_for_the_longest_socket_is_refused_naming_the_limit() {
        // The folder, a slash, and the longest name: exactly the limit fits.
        let fits = MAX_SOCKET_PATH - 1 - LONGEST_SOCKET_NAME;
        let folder = |length: usize| PathBuf::from(format!("/{}", "a".repeat(length - 1)));
        check_directory(&folder(fits)).unwrap();
        let error = check_directory(&folder(fits + 1)).unwrap_err().to_string();
        assert!(error.contains("107"), "{error}");
        assert!(error.contains("XDG_STATE_HOME"), "{error}");
        // The longest name the Claude helper binds is within the bound.
        let control = format!("claude-control-{}-{}.sock", "9".repeat(7), "9".repeat(20));
        assert!(control.len() <= LONGEST_SOCKET_NAME);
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
            reason: None,
        };
        assert!(approval().validate().is_ok());
        let mut bad = approval();
        bad.id = "not-an-id".into();
        assert!(bad.validate().is_err());
        let mut bad = approval();
        bad.input.insert("line".into(), "two\nlines".into());
        assert!(bad.validate().is_err());
        let mut bad = approval();
        bad.full.insert("other".into(), "text".into());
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
}
