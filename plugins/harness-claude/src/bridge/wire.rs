//! Wire protocol messages, snapshots, and pending command state for the Claude Mod bridge.

use super::{MAX_APPROVALS_BYTES, SWITCH_LATE, SWITCH_LATE_LOOK, SWITCH_LOOK, SWITCH_WAIT, limit};
use anyhow::Result;
use serde::{Deserialize, Serialize};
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
use vendetta_harness::native::{self, Approval, Delivery, Naming, Usage};
use vendetta_harness::status::Background;
use vendetta_harness::wire::ToolCall;
use vendetta_harness_claude::{EFFORTS, Switch, compacted_since, config_root, effort_of, switches};
use vendetta_protocol::State;
use vendetta_protocol::plan::TodoSnapshot;
use vendetta_protocol::{Answer, Question};

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Identity {
    pub(super) provider: String,
    pub(super) pid: u32,
    pub(super) process_start: String,
    pub(super) session_id: String,
}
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
#[derive(Default)]
pub(super) struct Snapshot {
    pub(super) v: u8,
    pub(super) seq: u64,
    pub(super) session_id: String,
    pub(super) cwd: String,
    pub(super) state: State,
    pub(super) can_submit: bool,
    /// Something its session started runs on or wakes it, whatever its state says.
    pub(super) goes_on: bool,
    /// The Mod knows a message that comes again by its id.
    pub(super) keeps_ids: bool,
    /// It sends the reply's text while someone reads along ([`super::reads`]).
    pub(super) live: bool,
    pub(super) question: Option<Question>,
    /// The key of the call that asks it.
    pub(super) question_call: Option<String>,
    pub(super) todos: Option<TodoSnapshot>,
    pub(super) todos_supported: bool,
    /// Its subagents' calls in flight, as the Mod sends them.
    pub(super) tools: Vec<Call>,
    /// The same calls as shown; their input is dropped on arrival.
    pub(super) shown: Vec<ToolCall>,
    /// The subagents Claude lists as working, whatever the main loop's state;
    /// display only.
    pub(super) subagents: Vec<native::Subagent>,
    /// What Claude's status line reads, once the Mod has a reading.
    pub(super) usage: Option<Usage>,
    /// The model and effort Claude's header names.
    pub(super) effort: Option<HeaderEffort>,
    /// The permission dialogs open now, a subagent's too, oldest first: the
    /// owner can answer each from Vendetta unless it is `terminal`.
    pub(super) approvals: Vec<Approval>,
    /// A dialog open in Claude's terminal that the Mod did not raise and
    /// cannot answer.
    pub(super) dialog: Option<native::Dialog>,
    /// A dialog the command it runs may open that the Mod cannot tell from
    /// that command's progress, for the worker to read off the screen.
    pub(super) unseen: Option<native::Dialog>,
    /// The newest model switch Vendetta asked for, and how it went.
    pub(super) switch: Option<native::ModelSwitch>,
    /// Work the session's turn left running in the background: sub-agents
    /// Claude lists as working, and the tasks its last turn's end named.
    pub(super) background: Vec<Background>,
    /// The usage limit the main loop's last turn ended on, until another starts.
    pub(super) limit: Option<limit::Hit>,
    /// The main loop's last turn ended on Claude's login refused, until another starts.
    pub(super) auth_failed: bool,
    /// The main loop's last turn ended on an unrecovered error, until another starts.
    pub(super) turn_error: bool,
    /// Claude's permission mode, as its engine reports it.
    pub(super) permission_mode: Option<String>,
    /// The main loop's current turn, which changes as each turn starts.
    pub(super) turn: Option<String>,
    /// The main conversation is being compacted.
    pub(super) compacting: bool,
    /// The conversation's display name as the keeper knows it (from `--name` or
    /// `session_title_changed`), until the transcript has it: `Some(None)` once it was cleared,
    /// `None` while nothing was said of it, as the Mod never does.
    pub(super) title: Option<Option<String>>,
}
impl Snapshot {
    pub(super) fn read(bytes: &[u8]) -> Result<Self> {
        let wire: WireSnapshot = serde_json::from_slice(bytes)?;
        Ok(Self {
            v: wire.v,
            seq: wire.seq,
            session_id: wire.session_id,
            cwd: wire.cwd,
            goes_on: false,
            state: wire.state,
            can_submit: wire.can_submit,
            keeps_ids: part::<bool>(wire.keeps_ids).unwrap_or(false),
            live: part::<bool>(wire.live).unwrap_or(false),
            question: part(wire.question),
            question_call: token(wire.question_call).map(|id| key_of(&id)),
            todos: part(wire.todos),
            todos_supported: wire.todos_supported,
            tools: part(wire.tools).unwrap_or_default(),
            shown: Vec::new(),
            subagents: part::<Vec<Listed>>(wire.subagents)
                .unwrap_or_default()
                .into_iter()
                .filter_map(Listed::shown)
                .filter(native::Subagent::valid)
                .take(native::MAX_SUBAGENTS)
                .collect(),
            usage: part(wire.usage),
            effort: part::<HeaderEffort>(wire.effort).filter(HeaderEffort::valid),
            approvals: approvals(wire.approvals),
            dialog: part::<native::Dialog>(wire.dialog).filter(|dialog| dialog.validate().is_ok()),
            unseen: part::<native::Dialog>(wire.unseen)
                .filter(|dialog| dialog.validate().is_ok() && dialog.question.is_some()),
            switch: part(wire.switch),
            background: part(wire.background).unwrap_or_default(),
            limit: part::<limit::Hit>(wire.limit).filter(limit::Hit::valid),
            auth_failed: part::<bool>(wire.auth_failed).unwrap_or(false),
            turn_error: false,
            permission_mode: token(wire.permission_mode),
            turn: token(wire.turn),
            compacting: part::<bool>(wire.compacting).unwrap_or(false),
            title: None,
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
/// As many of `open` as an inspection's answer holds in `left` bytes.
pub(super) fn fitting(open: impl Iterator<Item = Approval>, mut left: usize) -> Vec<Approval> {
    open.filter(|approval| {
        // With the comma or bracket after it.
        let bytes = serde_json::to_vec(approval).map_or(usize::MAX, |said| said.len() + 1);
        let rest = left.checked_sub(bytes);
        left = rest.unwrap_or(left);
        rest.is_some()
    })
    .take(native::MAX_APPROVALS)
    .collect()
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
#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Settlement {
    Accepted,
    Rejected,
    Uncertain,
    /// Run, and a dialog it opened waits for an answer in Claude's terminal.
    Terminal,
    /// Unsent: Escape in the terminal stopped the session, and Claude takes
    /// nothing from the Mod until someone types there.
    Stopped,
    /// Unsent: the owner types in Claude's prompt just now.
    Busy,
    /// Unsent: Claude's question cannot take this answer; another can answer it.
    Invalid,
    /// A Send now interrupt left unsent: the prompts it was for already
    /// joined the running turn, which goes on with them.
    Taken,
    /// A Send now interrupt that ended the turn just after it took its prompt.
    ReadAndStopped,
    /// A Send now interrupt left unsent: its prompt still waits, but the
    /// running turn took an earlier one, so it goes when that turn ends.
    AfterTurn,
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
/// The most characters of a command's output the helper passes on.
pub(super) const MAX_OUTPUT_CHARS: usize = 12_000;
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
/// Whether `id` is a command's, as the helper or the worker makes one.
pub(super) fn command_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
#[derive(Deserialize)]
pub(super) struct External {
    pub(super) v: u8,
    pub(super) identity: Identity,
    #[serde(flatten)]
    pub(super) op: Operation,
}
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Operation {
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
        /// The command's id, when the worker names it itself.
        #[serde(default)]
        request: Option<String>,
    },
    Answer {
        question_id: String,
        #[serde(default)]
        answers: Vec<Answer>,
        cancel: bool,
    },
    Interrupt {
        /// Send now: only while a prompt the Mod holds still waits.
        #[serde(default)]
        held: bool,
        /// Send now's prompt, by the command id the Mod accepted it under.
        #[serde(default)]
        prompt: Option<String>,
    },
    Approve {
        approval_id: String,
        allow: bool,
        #[serde(default)]
        words: Option<String>,
        /// Saves the rules it offers too.
        #[serde(default)]
        always: bool,
    },
    Withdraw {
        prompt: String,
    },
    /// The owner's own message after Escape, put in Claude's prompt for the
    /// worker to enter there.
    Type {
        text: String,
        #[serde(default)]
        request: Option<String>,
    },
    /// Whether that message, by its command id, stands in the prompt alone.
    Alone {
        prompt: String,
    },
    /// The reply as it is written, once there is more of it than `after` (`vendetta_harness::live`).
    Live {
        #[serde(default)]
        after: Option<String>,
        wait_ms: u64,
    },
    /// The Mod's posts are refused until Claude loads its organization policy:
    /// told by a process the Mod starts (`bridge-note`), which is not refused.
    PolicyWait,
}
pub(super) struct Pending {
    pub(super) id: String,
    pub(super) session_id: String,
    pub(super) command: Option<Value>,
    pub(super) stream: UnixStream,
    pub(super) deadline: Instant,
    pub(super) dispatched: bool,
    pub(super) queued: Option<Queued>,
    /// A text submission or a typed message, whose acceptance names its fate by this command's id.
    pub(super) submit: bool,
    /// The approval this answers, gone once it is accepted.
    pub(super) approval: Option<String>,
}
/// A busy native session queues remote prompts; `$.prompt.submit` settles
/// only at dequeue, and Claude hides a mod's own queue rows from its hooks.
/// Claude's enqueue rows carry no text, so acceptance requires exactly one
/// new enqueue row in the exact conversation while this prompt is in flight.
pub(super) struct Queued {
    pub(super) path: PathBuf,
    pub(super) offset: u64,
}
impl Queued {
    pub(super) fn new(session_id: &str) -> Option<Self> {
        let path = transcript(session_id)?;
        let offset = fs::metadata(&path).ok()?.len();
        Some(Self { path, offset })
    }
    pub(super) fn recorded(&self, session_id: &str) -> bool {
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
