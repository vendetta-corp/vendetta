//! What the Mod sends, and what Claude's header and transcript tell of a switch.

use super::{SWITCH_LATE, SWITCH_LATE_LOOK, SWITCH_LOOK, SWITCH_WAIT};
use anyhow::Result;
use serde::Deserialize;
use serde_json::Value;
use std::{
    fs,
    io::Read,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::Instant,
};
use vendetta_harness::Reported;
use vendetta_harness::edits::key_of;
use vendetta_harness::native::{self, Approval, Delivery};
use vendetta_harness::wire::ToolCall;
use vendetta_harness_claude::{EFFORTS, Switch, compacted_since, config_root, effort_of, switches};
use vendetta_keeper::MAX_APPROVALS_BYTES;
use vendetta_keeper::wire::{Hit, Identity, Queued, Settlement, Snapshot, fitting};
use vendetta_protocol::State;

// What the Mod sends. A Mod outlives the helper that started with it: Claude
// reloads a changed Mod only between turns, and an upgrade replaces the helper
// at once, so this build reads a Mod from the release before or after it. A
// field this build does not know is ignored, and a part of a snapshot it cannot
// read is left out; what it reads is checked as ever.
#[derive(Deserialize)]
pub(super) struct Bootstrap {
    pub(super) v: u8,
    pub(super) session_id: String,
    pub(super) cwd: String,
}
/// A snapshot as it arrives: the session's state, and parts read one by one.
#[derive(Deserialize)]
pub(super) struct WireSnapshot {
    pub(super) v: u8,
    pub(super) seq: u64,
    pub(super) session_id: String,
    pub(super) cwd: String,
    pub(super) state: State,
    pub(super) can_submit: bool,
    #[serde(default)]
    pub(super) r#mod: Option<Value>,
    #[serde(default)]
    pub(super) keeps_ids: Option<Value>,
    #[serde(default)]
    pub(super) live: Option<Value>,
    #[serde(default)]
    pub(super) question: Option<Value>,
    #[serde(default)]
    pub(super) question_call: Option<Value>,
    #[serde(default)]
    pub(super) todos: Option<Value>,
    #[serde(default)]
    pub(super) todos_supported: bool,
    #[serde(default)]
    pub(super) tools: Option<Value>,
    #[serde(default)]
    pub(super) subagents: Option<Value>,
    #[serde(default)]
    pub(super) usage: Option<Value>,
    #[serde(default)]
    pub(super) effort: Option<Value>,
    #[serde(default)]
    pub(super) approvals: Vec<Value>,
    #[serde(default)]
    pub(super) dialog: Option<Value>,
    #[serde(default)]
    pub(super) unseen: Option<Value>,
    #[serde(default)]
    pub(super) switch: Option<Value>,
    #[serde(default)]
    pub(super) background: Option<Value>,
    #[serde(default)]
    pub(super) left: Option<Value>,
    #[serde(default)]
    pub(super) limit: Option<Value>,
    #[serde(default)]
    pub(super) auth_failed: Option<Value>,
    #[serde(default)]
    pub(super) permission_mode: Option<Value>,
    #[serde(default)]
    pub(super) turn: Option<Value>,
    #[serde(default)]
    pub(super) compacting: Option<Value>,
}
/// What Claude's header says the next prompt runs with. With no `level`, the
/// model runs at the `wanted` one, else its default, under `cap`, lowered to one
/// it takes. `unknown` where the level cannot be told.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(super) struct HeaderEffort {
    model: String,
    #[serde(default)]
    unknown: bool,
    #[serde(default)]
    level: Option<String>,
    #[serde(default)]
    wanted: Option<String>,
    #[serde(default)]
    cap: Option<String>,
}
impl HeaderEffort {
    /// Of a Claude without a terminal, by the name it shows for the model: `level` is `None` when
    /// the effort is not known yet, `Some(None)` when Claude names none (the model's default), or
    /// `Some(Some(level))`.
    pub(super) fn named(model: String, level: Option<Option<String>>) -> Option<Self> {
        let (unknown, level) = match level {
            None => (true, None),
            Some(None) => (false, None),
            Some(Some(level)) if EFFORTS.contains(&level.as_str()) => (false, Some(level)),
            Some(Some(_)) => (true, None),
        };
        let effort = Self {
            model,
            unknown,
            level,
            wanted: None,
            cap: None,
        };
        effort.valid().then_some(effort)
    }
    fn valid(&self) -> bool {
        !self.model.is_empty()
            && self.model.len() <= 128
            && !self.model.chars().any(char::is_control)
            && [&self.level, &self.wanted, &self.cap]
                .into_iter()
                .flatten()
                .all(|level| EFFORTS.contains(&level.as_str()))
    }
    /// With what the model takes from Claude's catalogs under `config`.
    pub(super) fn running(&self, config: Option<&Path>) -> native::Running {
        native::Running {
            model: self.model.clone(),
            effort: self.level.clone().or_else(|| {
                if self.unknown {
                    return None;
                }
                effort_of(
                    config?,
                    &self.model,
                    self.wanted.as_deref(),
                    self.cap.as_deref(),
                )
            }),
        }
    }
}
/// A model or effort Claude's header newly names, until its transcript, which
/// `agent_info` reads, tells of it too: Claude writes that a moment later.
pub(super) struct Switching {
    /// What the header named when last told of; none in a helper's first header.
    was: Option<HeaderEffort>,
    now: HeaderEffort,
    /// The transcript's length when last read.
    read: Option<u64>,
    /// Told already, or nothing to tell but a line that comes yet.
    told: bool,
    pub(super) look: Instant,
    /// Told by then whatever the transcript says: nothing may ever be written, as
    /// for a level the environment sets, or a subagent viewed in the terminal.
    /// Once told, given up by then.
    pub(super) until: Instant,
}
impl Switching {
    pub(super) fn new(was: HeaderEffort, now: HeaderEffort) -> Self {
        let at = Instant::now();
        Self {
            was: Some(was),
            now,
            read: None,
            told: false,
            look: at,
            until: at + SWITCH_WAIT,
        }
    }
    /// For the header a helper that replaced another first reads: no change in
    /// itself, but one made meanwhile is told once its line is there.
    pub(super) fn handed_over(now: HeaderEffort) -> Self {
        let at = Instant::now();
        Self {
            was: None,
            now,
            read: None,
            told: true,
            look: at,
            until: at + SWITCH_WAIT,
        }
    }
    /// The header names another before this was told: both are, as one change.
    pub(super) fn then(self, header: HeaderEffort, now: HeaderEffort) -> Self {
        let was = self.was.filter(|_| !self.told).unwrap_or(header);
        Self::new(was, now)
    }
    /// Whether to tell of the change now, and whether to look no more.
    pub(super) fn look(&mut self, lines: &mut SwitchLines, session_id: &str) -> (bool, bool) {
        let at = Instant::now();
        if at >= self.look {
            if lines.transcript.is_none() {
                lines.transcript = transcript(session_id);
            }
            // Finding it reads Claude's folders; looking at it is one `stat`.
            self.look = at
                + if self.told {
                    SWITCH_LATE_LOOK
                } else if lines.transcript.is_none() {
                    SWITCH_LOOK * 5
                } else {
                    SWITCH_LOOK
                };
            if self.recorded(lines, session_id) {
                return (true, true);
            }
        }
        if at < self.until {
            return (false, false);
        }
        if self.told {
            return (false, true);
        }
        // A line that comes only now is told of too.
        self.told = true;
        self.look = at + SWITCH_LATE_LOOK;
        self.until = at + SWITCH_LATE;
        (true, false)
    }
    /// Whether the transcript newly records what the header names: `agent_info`
    /// takes the model from its last `/model` line, and the effort from the
    /// `/effort` line after it, else from the header.
    fn recorded(&mut self, lines: &mut SwitchLines, session_id: &str) -> bool {
        let Some(path) = &lines.transcript else {
            return false;
        };
        let length = fs::metadata(path).ok().map(|meta| meta.len());
        if length.is_none() || length == self.read {
            return false;
        }
        self.read = length;
        let (switches, end) = switches(path, session_id, lines.counted, lines.since);
        let (mut model, mut effort) = (None, None);
        for switch in &switches {
            match switch {
                Switch::Model(name) => (model, effort) = (Some(name), None),
                Switch::Effort(level) => effort = Some(level),
            }
        }
        let same = self
            .was
            .as_ref()
            .is_none_or(|was| was.model == self.now.model);
        let recorded = !switches.is_empty()
            && model.map_or(same, |name| *name == self.now.model)
            && effort.is_none_or(|level| {
                *level == self.now.level
                    || level.is_some()
                        && *level == self.now.running(config_root(path).as_deref()).effort
            });
        if recorded {
            lines.counted = end;
        }
        recorded
    }
}
/// A compaction the Mod no longer reports, until the transcript, which `agent_info` reads, tells of
/// it too: the context from before would be read until the next response else.
pub(super) struct Compacted {
    /// When it began.
    since: i64,
    /// The transcript's length when last read.
    read: Option<u64>,
    pub(super) look: Instant,
    /// Told by then whatever the transcript says: nothing is written of one that failed.
    pub(super) until: Instant,
}
impl Compacted {
    pub(super) fn new(since: i64) -> Self {
        let at = Instant::now();
        Self {
            since,
            read: None,
            look: at,
            until: at + SWITCH_WAIT,
        }
    }
    /// Whether to tell of it now.
    pub(super) fn look(&mut self, lines: &mut SwitchLines, session_id: &str) -> bool {
        let at = Instant::now();
        if at < self.look {
            return false;
        }
        if lines.transcript.is_none() {
            lines.transcript = transcript(session_id);
        }
        // Finding it reads Claude's folders; looking at it is one `stat`.
        self.look = at + SWITCH_LOOK * if lines.transcript.is_none() { 5 } else { 1 };
        if at >= self.until {
            return true;
        }
        let Some(path) = &lines.transcript else {
            return false;
        };
        let length = fs::metadata(path).ok().map(|meta| meta.len());
        if length.is_none() || length == self.read {
            return false;
        }
        self.read = length;
        compacted_since(path, session_id, self.since)
    }
}
/// The lines of the session's transcript that record a switch, each counted
/// for one: an earlier one with the same value is not the next's.
#[derive(Default)]
pub(super) struct SwitchLines {
    pub(super) transcript: Option<PathBuf>,
    /// Where the last counted ends.
    counted: u64,
    /// Those from before are of an earlier process or helper, in milliseconds.
    since: i64,
}
impl SwitchLines {
    pub(super) fn since(since: i64) -> Self {
        Self {
            since,
            ..Self::default()
        }
    }
}
/// The session's transcript, where Claude keeps one yet.
pub(super) fn transcript(session_id: &str) -> Option<PathBuf> {
    let claude = &vendetta_harness_claude::Claude;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let roots = vendetta_harness::Plugin::session_roots(claude, home.as_deref());
    let (path, _) = vendetta_harness::served::find_session(claude, &roots, session_id).ok()??;
    Some(path)
}
/// A short token the Mod names (a permission mode, a turn id), else nothing:
/// ASCII letters, digits, and `-_.:`, at most 64. Never free text.
pub(super) fn token(value: Option<Value>) -> Option<String> {
    part::<String>(value).filter(|text| {
        !text.is_empty()
            && text.len() <= 64
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    })
}
/// A part of a snapshot in this build's shape, or left out.
pub(super) fn part<T: serde::de::DeserializeOwned>(value: Option<Value>) -> Option<T> {
    value
        .filter(|value| !value.is_null())
        .and_then(|value| serde_json::from_value(value).ok())
}
/// Every command and watcher the main loop's last ended turn left running.
#[derive(Deserialize)]
pub(super) struct Left {
    /// When it ended, in milliseconds.
    pub(super) at: i64,
    /// Their ids.
    pub(super) named: Vec<String>,
}
/// What the Mod says of its session, read and not yet checked.
pub(super) struct Sent {
    pub(super) v: u8,
    pub(super) seq: u64,
    pub(super) session_id: String,
    pub(super) cwd: String,
    /// The Mod's version; none from one of a release that told none.
    pub(super) version: Option<String>,
    /// Its subagents' calls in flight; their input is dropped as they are shown.
    pub(super) tools: Vec<Call>,
    /// The model and effort Claude's header names.
    pub(super) effort: Option<HeaderEffort>,
    pub(super) left: Option<Left>,
    pub(super) snapshot: Snapshot,
}
impl Sent {
    pub(super) fn read(bytes: &[u8]) -> Result<Self> {
        let wire: WireSnapshot = serde_json::from_slice(bytes)?;
        let snapshot = Snapshot {
            goes_on: false,
            state: wire.state,
            can_submit: wire.can_submit,
            keeps_ids: part::<bool>(wire.keeps_ids).unwrap_or(false),
            live: part::<bool>(wire.live).unwrap_or(false),
            question: part(wire.question),
            question_call: token(wire.question_call).map(|id| key_of(&id)),
            todos: part(wire.todos),
            todos_supported: wire.todos_supported,
            shown: Vec::new(),
            subagents: part::<Vec<Listed>>(wire.subagents)
                .unwrap_or_default()
                .into_iter()
                .filter_map(Listed::shown)
                .filter(native::Subagent::valid)
                .take(native::MAX_SUBAGENTS)
                .collect(),
            usage: part(wire.usage),
            approvals: approvals(wire.approvals),
            dialog: part::<native::Dialog>(wire.dialog).filter(|dialog| dialog.validate().is_ok()),
            unseen: part::<native::Dialog>(wire.unseen)
                .filter(|dialog| dialog.validate().is_ok() && dialog.question.is_some()),
            switch: part(wire.switch),
            background: part(wire.background).unwrap_or_default(),
            limit: part::<Hit>(wire.limit).filter(Hit::valid),
            auth_failed: part::<bool>(wire.auth_failed).unwrap_or(false),
            turn_error: None,
            permission_mode: token(wire.permission_mode),
            turn: token(wire.turn),
            compacting: part::<bool>(wire.compacting).unwrap_or(false),
            title: None,
        };
        Ok(Self {
            v: wire.v,
            seq: wire.seq,
            session_id: wire.session_id,
            cwd: wire.cwd,
            version: token(wire.r#mod),
            tools: part(wire.tools).unwrap_or_default(),
            effort: part::<HeaderEffort>(wire.effort).filter(HeaderEffort::valid),
            left: part::<Left>(wire.left)
                .filter(|left| left.named.len() <= vendetta_harness::status::MAX_BACKGROUND),
            snapshot,
        })
    }
}
/// The dialogs that can be shown, as far as an inspection's answer holds them:
/// any other is answered in the terminal, and the state still counts.
fn approvals(sent: Vec<Value>) -> Vec<Approval> {
    let open = sent.into_iter().filter_map(|value| {
        let mut approval: Approval = serde_json::from_value(value).ok()?;
        approval.call = approval.call.map(|id| key_of(&id));
        approval.validate().ok()?;
        Some(approval)
    });
    fitting(open, MAX_APPROVALS_BYTES)
}
/// A subagent's call as the Mod sends it: the tool and the first line of each
/// string field of its input, which the shown line picks from.
#[derive(Deserialize)]
pub(super) struct Call {
    pub(super) tool: String,
    pub(super) input: serde_json::Map<String, Value>,
    pub(super) done: bool,
}
impl Call {
    pub(super) fn valid(&self) -> bool {
        !self.tool.is_empty()
            && self.tool.len() <= 256
            && self.input.len() <= 16
            && self.input.iter().all(|(key, value)| {
                key.len() <= 64 && value.as_str().is_some_and(|text| text.len() <= 1024)
            })
    }
    pub(super) fn shown(self) -> ToolCall {
        let (name, detail) = vendetta_harness::tool_call(&self.tool, &Value::Object(self.input));
        ToolCall {
            name,
            detail,
            done: self.done,
        }
    }
}
/// A working subagent as the Mod lists it, its calls as it sends them.
#[derive(Deserialize)]
pub(super) struct Listed {
    pub(super) id: String,
    pub(super) description: String,
    pub(super) status: native::SubagentStatus,
    #[serde(default)]
    pub(super) kind: Option<String>,
    #[serde(default)]
    pub(super) name: Option<String>,
    #[serde(default)]
    pub(super) model: Option<String>,
    #[serde(default)]
    pub(super) started_ms: Option<i64>,
    #[serde(default)]
    pub(super) activity: Option<String>,
    #[serde(default)]
    pub(super) tools: Vec<Call>,
}
impl Listed {
    /// Its calls are checked as the main loop's are, then shown; a subagent
    /// with one that fails is left out, as is any the build cannot read.
    pub(super) fn shown(self) -> Option<native::Subagent> {
        (self.tools.len() <= 4 && self.tools.iter().all(Call::valid)).then(|| native::Subagent {
            id: self.id,
            description: self.description,
            status: self.status,
            kind: self.kind,
            name: self.name,
            model: self
                .model
                .as_deref()
                .map(vendetta_harness::usage::model_name),
            started_ms: self.started_ms,
            activity: self.activity,
            tools: self.tools.into_iter().map(Call::shown).collect(),
        })
    }
}
/// The session's slash commands as the Mod reads them from `$.command.list()`.
#[derive(Deserialize)]
pub(super) struct CommandList {
    pub(super) v: u8,
    pub(super) session_id: String,
    pub(super) commands: Vec<Reported>,
}
#[derive(Deserialize)]
pub(super) struct Poll {
    pub(super) v: u8,
    pub(super) session_id: String,
    /// Asks to be answered once there is a command, not at once ([`Held`]).
    #[serde(default)]
    pub(super) wait: bool,
    /// Whether it may be left open for [`QUIET_HOLD`], which a Mod of another release may not.
    #[serde(default)]
    pub(super) long: bool,
    /// Whether it is left open only while a turn is at work: `claude -p` ends once no request of
    /// the Mod's is open.
    #[serde(default)]
    pub(super) turn: bool,
}
/// Where a poll left open is answered.
pub(super) enum Asked {
    /// The event of this number, on the Mod's pipe.
    Pipe(u64),
    /// A request on the control socket, from a Mod of the release before.
    Http(UnixStream),
}
/// The Mod's poll, left unanswered until a command comes for it.
pub(super) struct Held {
    pub(super) asked: Asked,
    pub(super) since: Instant,
    pub(super) long: bool,
    pub(super) turn: bool,
}
#[derive(Deserialize)]
pub(super) struct Settle {
    pub(super) v: u8,
    pub(super) id: String,
    pub(super) session_id: String,
    pub(super) status: Settlement,
    /// An accepted submission: held for the turn, or already in Claude's input.
    #[serde(default)]
    pub(super) delivery: Option<Delivery>,
    /// What the chat reads of a command the Mod answered or refused itself:
    /// an info-only panel's answer, or why a panel was not run.
    #[serde(default)]
    pub(super) output: Option<String>,
}
/// What became of a prompt after its settlement, as the Mod saw it.
#[derive(Deserialize)]
pub(super) struct Fate {
    pub(super) v: u8,
    pub(super) session_id: String,
    pub(super) id: String,
    pub(super) state: Delivery,
}
/// A permission dialog that ended, whose transcript does not say so; `owner` when they are known to
/// have answered it.
#[derive(Deserialize)]
pub(super) struct Ended {
    pub(super) v: u8,
    pub(super) session_id: String,
    pub(super) call: String,
    pub(super) tool: String,
    pub(super) allowed: bool,
    pub(super) subagent: bool,
    pub(super) owner: bool,
}
/// What is new of the reply being written (`live.js`).
#[derive(Deserialize)]
pub(super) struct ReplyText {
    pub(super) v: u8,
    pub(super) session_id: String,
    pub(super) pieces: Vec<ReplyPiece>,
}
#[derive(Deserialize)]
pub(super) struct ReplyPiece {
    pub(super) block: u64,
    /// `text` is all of the block so far, not more of it.
    #[serde(default)]
    pub(super) whole: bool,
    pub(super) text: String,
    /// The row it is, once whole.
    #[serde(default)]
    pub(super) source: Option<String>,
    #[serde(default)]
    pub(super) gone: bool,
}
/// The row Claude stored messages as, each its `part` of it (`rows.js`).
#[derive(Deserialize)]
pub(super) struct Stored {
    pub(super) v: u8,
    pub(super) session_id: String,
    pub(super) row: String,
    pub(super) prompts: Vec<StoredPrompt>,
}
#[derive(Deserialize)]
pub(super) struct StoredPrompt {
    pub(super) id: String,
    pub(super) part: u32,
}
/// The Mod's posts are refused until Claude loads its organization policy: told on the worker's
/// socket by a process the Mod starts (`bridge-note`), which is not refused.
#[derive(Deserialize)]
pub(super) struct PolicyNote {
    #[serde(rename = "op")]
    _op: PolicyWait,
    pub(super) v: u8,
    pub(super) identity: Identity,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum PolicyWait {
    PolicyWait,
}
/// A busy native session queues remote prompts; `$.prompt.submit` settles
/// only at dequeue, and Claude hides a mod's own queue rows from its hooks.
/// Claude's enqueue rows carry no text, so acceptance requires exactly one
/// new enqueue row in the exact conversation while this prompt is in flight.
pub(super) fn queued(session_id: &str) -> Option<Queued> {
    let path = transcript(session_id)?;
    let offset = fs::metadata(&path).ok()?.len();
    Some(Queued { path, offset })
}
pub(super) fn recorded(was: &Queued, session_id: &str) -> bool {
    use std::io::{BufRead, Seek, SeekFrom};
    let Ok(mut file) = fs::File::open(&was.path) else {
        return false;
    };
    if file.seek(SeekFrom::Start(was.offset)).is_err() {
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
