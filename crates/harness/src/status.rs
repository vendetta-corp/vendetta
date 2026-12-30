//! An agent's status record: what a harness's hook or native bridge last
//! saw of it, one JSON file per agent and conversation in the state
//! directory, which the worker reads on every scan.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{fs, os::unix::fs::DirBuilderExt, path::Path};
use vendetta_protocol::{State, history::Activity};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HookRecord {
    pub provider: String,
    pub pid: u32,
    pub process_start: String,
    /// `pid` is the background server that runs the conversation, for
    /// whichever agents show it (`shared_server`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    pub session_id: String,
    pub state: State,
    #[serde(default)]
    pub activity: Option<Activity>,
    #[serde(default)]
    pub question_pending: Option<bool>,
    /// The key of the tool call that asks the question pending, where its transcript tells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_call: Option<String>,
    pub detail: String,
    /// When the observed state last changed.
    pub updated_ms: i64,
    /// The agent's working directory and terminal variables
    /// ([`vendetta_protocol_rt::process::terminal_variables`]) as its hook ran: where the
    /// history places it once it has exited.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terminal: Vec<String>,
    /// Native marker liveness; never an activity time.
    #[serde(default)]
    pub heartbeat_ms: i64,
    /// A native record no helper keeps fresh: its Mod stopped reporting.
    /// The worker's reading, never written.
    #[serde(skip)]
    pub stale: bool,
    /// Work its last turn left running in the background, as its harness
    /// reports it: what keeps a finished turn working ([`Background`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub background: Vec<Background>,
    /// While [`State::Limited`]: when the usage limit its last turn ended on
    /// resets, where the harness knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_resets_ms: Option<i64>,
    /// Its last turn ended on its provider refusing the login, until another
    /// starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_failed: Option<vendetta_protocol::AuthFailed>,
    /// While unknown: its Mod's reports are refused until Claude loads the
    /// organization's policy, so it waits on that, not on a broken integration.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub policy_wait: bool,
    /// While background work keeps its ended turn working: when the turn
    /// ended ([`HookRecord::background_shown`]). The worker's reading, never written.
    #[serde(skip)]
    pub background_since_ms: Option<i64>,
    /// Its harness's permission mode as it last said it (`default`, `plan`,
    /// …), kept across records that omit it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// When the model or effort its next prompt runs with last changed, or its
    /// context was compacted, once the harness's own records tell of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice_ms: Option<i64>,
    /// While it compacts its conversation, as its harness says it began and
    /// until it says it ended, failed or was cut off: since when. A fact beside
    /// `state`, which stays what it was: a compaction is no turn, and its end
    /// no turn's end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacting_ms: Option<i64>,
    /// The harness's id of the turn this record belongs to, where it names
    /// one: a new id while running is a new turn, even with no idle between.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    /// A dialog the command it runs may open, which its Mod cannot tell from
    /// that command's progress: open once its screen asks this `question`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unseen: Option<vendetta_protocol::Dialog>,
    /// Its harness resumed the conversation on another provider's model than
    /// its last turn ran on, by no choice of the owner's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_moved: Option<ModelMoved>,
    /// While [`State::Approval`], of a harness that tells its open approvals
    /// apart: when the newest of them opened. A later one is news though the
    /// state stays the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_ms: Option<i64>,
    /// It runs without a terminal, under a keeper of its harness's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub headless: bool,
    /// The conversation's display name as its keeper knows it (from `--name` or
    /// `session_title_changed`), shown while the transcript has no title yet and
    /// below the owner's own rename.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// A resumed conversation's move to another provider's model. Models are
/// `provider/id`; never the provider's text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelMoved {
    pub from: String,
    pub to: String,
    /// The harness signed the earlier provider's login out itself.
    #[serde(default)]
    pub login_expired: bool,
    /// When it moved: which move this is.
    pub at_ms: i64,
}

/// The most background items a record carries.
pub const MAX_BACKGROUND: usize = 64;

/// One piece of work a session's turn left running in the background, which
/// wakes the session when it ends: one place every harness reports it in, and
/// the apps read sub-agents from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Background {
    /// The harness's id for it: a sub-agent's or a task's.
    pub id: String,
    pub kind: BackgroundKind,
    /// A background shell whose own command holds a listening TCP socket,
    /// steadily: a server, which does not keep the session working
    /// ([`crate::serving`]). Judged by whoever can see its processes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub serving: bool,
    /// The commands a background shell runs now, of a harness that runs them
    /// itself, with no shell process: the worker judges by them whether it serves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundKind {
    /// A sub-agent the session started.
    Subagent,
    /// A background task other than a shell or a watcher (a workflow, an MCP task).
    Task,
    /// A background shell command.
    Shell,
    /// A watcher: each line it prints wakes the session.
    Monitor,
    #[serde(other)]
    Other,
}

impl Background {
    pub fn valid(&self) -> bool {
        !self.id.is_empty() && self.id.len() <= 128 && !self.id.chars().any(char::is_control)
    }
}

/// The detail a record shows while background work keeps its ended turn working.
pub const BACKGROUND_DETAIL: &str = "Waiting on background work";

/// The state a record shows: a turn that ended (idle, or done and ready for the
/// owner, with no question) while background work other than a server still
/// runs (a sub-agent, a task, a watcher, a shell whose tree listens on nothing)
/// reads running until that work ends: the owner hears it finished only then,
/// its managers at once, naming the work (the worker's relay).
pub fn shown_state(state: State, question: bool, detail: &str, background: &[Background]) -> State {
    let ended = match state {
        State::Idle => true,
        State::Input => !question && Activity::of(state, detail) == Activity::Completed,
        _ => false,
    };
    if ended && background.iter().any(|work| !work.serving) {
        State::Running
    } else {
        state
    }
}

/// Where process `pid` runs, as its record says it: its working directory and
/// terminal variables. A shared server is nowhere: it has its first client's.
pub(crate) fn place(pid: u32, shared: bool) -> (String, Vec<String>) {
    if shared {
        return Default::default();
    }
    let cwd = vendetta_protocol_rt::process::cwd(pid)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    (cwd, vendetta_protocol_rt::process::terminal_variables(pid))
}

impl HookRecord {
    /// Whether `directory` holds a record of the same agent and conversation
    /// that says something later, as a hook's of an approval asked for after
    /// the tool call a transcript shows.
    pub fn outdated(&self, directory: &Path) -> bool {
        fs::read(self.file(directory))
            .ok()
            .and_then(|raw| serde_json::from_slice::<Self>(&raw).ok())
            .is_some_and(|last| {
                last.process_start == self.process_start && last.updated_ms > self.updated_ms
            })
    }

    /// Its file in `directory`.
    pub fn file(&self, directory: &Path) -> std::path::PathBuf {
        directory.join(format!("{}-{}.json", self.pid, self.session_id))
    }

    /// Writes the record into `directory` whole, replacing the agent's last
    /// record of the same conversation.
    pub fn write(&self, directory: &Path) -> Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let destination = self.file(directory);
        // A record that omits the permission mode keeps the last one said.
        let kept;
        let record = if self.permission_mode.is_none() {
            kept = Self {
                permission_mode: fs::read(&destination)
                    .ok()
                    .and_then(|raw| serde_json::from_slice::<Self>(&raw).ok())
                    .filter(|last| last.process_start == self.process_start)
                    .and_then(|last| last.permission_mode),
                ..self.clone()
            };
            &kept
        } else {
            self
        };
        let temporary = directory.join(format!(".{}-{}.tmp", self.pid, std::process::id()));
        vendetta_protocol_rt::write_atomic(
            &temporary,
            &destination,
            &serde_json::to_vec(record)?,
            vendetta_protocol_rt::Atomic::UNSYNCED,
        )
    }

    /// The background work that keeps its ended turn working: the items other than servers.
    pub fn background_jobs(&self) -> usize {
        self.background.iter().filter(|work| !work.serving).count()
    }

    /// The record as shown ([`shown_state`]).
    pub fn background_shown(mut self) -> Self {
        let question = self.question_pending == Some(true);
        let shown = shown_state(self.state, question, &self.detail, &self.background);
        if shown != self.state {
            // The record's time is still its ended turn's: it changes with the state.
            self.background_since_ms = Some(self.updated_ms);
            self.state = shown;
            self.activity = Some(Activity::Working);
            // A native record's detail names its state.
            self.detail = match self.detail.split_once("-native-") {
                Some((id, _)) => crate::native::detail(id, "running"),
                None => BACKGROUND_DETAIL.into(),
            };
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(kind: BackgroundKind) -> Background {
        Background {
            id: "b".into(),
            kind,
            serving: false,
            commands: Vec::new(),
        }
    }

    #[test]
    fn background_work_keeps_an_ended_turn_running() {
        // Every kind counts, but a shell that serves.
        let agent = [work(BackgroundKind::Subagent)];
        for kind in [
            BackgroundKind::Subagent,
            BackgroundKind::Task,
            BackgroundKind::Shell,
            BackgroundKind::Monitor,
            BackgroundKind::Other,
        ] {
            assert_eq!(
                shown_state(State::Idle, false, "", &[work(kind)]),
                State::Running
            );
        }
        assert_eq!(shown_state(State::Idle, false, "", &[]), State::Idle);
        let server = Background {
            serving: true,
            ..work(BackgroundKind::Shell)
        };
        assert_eq!(
            shown_state(State::Idle, false, "", std::slice::from_ref(&server)),
            State::Idle
        );
        assert_eq!(
            shown_state(
                State::Idle,
                false,
                "",
                &[server, work(BackgroundKind::Shell)]
            ),
            State::Running
        );
        // A turn done and ready for the owner (omp's end) too; never a question
        // or a dialog waiting on the owner.
        let done = "Turn complete · ready for you";
        assert_eq!(
            shown_state(State::Input, false, done, &agent),
            State::Running
        );
        assert_eq!(shown_state(State::Input, true, done, &agent), State::Input);
        assert_eq!(
            shown_state(State::Input, false, "Question", &agent),
            State::Input
        );
        assert_eq!(
            shown_state(State::Approval, false, "", &agent),
            State::Approval
        );
        assert_eq!(
            shown_state(State::Unknown, false, "", &agent),
            State::Unknown
        );
    }

    #[test]
    fn a_shown_record_says_it_waits() {
        let record = |detail: &str| HookRecord {
            provider: "omp".into(),
            pid: 1,
            process_start: "1".into(),
            shared: false,
            session_id: "s".into(),
            state: State::Input,
            activity: Some(Activity::Completed),
            question_pending: Some(false),
            question_call: None,
            detail: detail.into(),
            updated_ms: 1,
            cwd: String::new(),
            terminal: Vec::new(),
            heartbeat_ms: 0,
            stale: false,
            background: vec![work(BackgroundKind::Task)],
            limit_resets_ms: None,
            auth_failed: None,
            background_since_ms: None,
            policy_wait: false,
            permission_mode: None,
            choice_ms: None,
            compacting_ms: None,
            headless: false,
            title: None,
            turn: None,
            unseen: None,
            model_moved: None,
            approval_ms: None,
        };
        let shown = record("Turn complete · ready for you").background_shown();
        assert_eq!(
            (shown.state, shown.activity, shown.detail.as_str()),
            (State::Running, Some(Activity::Working), BACKGROUND_DETAIL)
        );
        // Since its turn ended, with its one job.
        assert_eq!(
            (shown.background_since_ms, shown.background_jobs()),
            (Some(1), 1)
        );
        let unknown: Background =
            serde_json::from_str(r#"{"id":"x","kind":"something_new"}"#).unwrap();
        assert_eq!(unknown.kind, BackgroundKind::Other);
    }

    #[test]
    fn a_record_without_a_permission_mode_keeps_the_last_one_said() {
        let dir = tempfile::tempdir().unwrap();
        let record = |mode: Option<&str>, start: &str| HookRecord {
            provider: "codex".into(),
            pid: 7,
            process_start: start.into(),
            shared: false,
            session_id: "s".into(),
            state: State::Running,
            activity: None,
            question_pending: None,
            question_call: None,
            detail: String::new(),
            updated_ms: 1,
            cwd: String::new(),
            terminal: Vec::new(),
            heartbeat_ms: 0,
            stale: false,
            background: Vec::new(),
            limit_resets_ms: None,
            choice_ms: None,
            compacting_ms: None,
            headless: false,
            title: None,
            auth_failed: None,
            policy_wait: false,
            background_since_ms: None,
            permission_mode: mode.map(str::to_owned),
            turn: None,
            unseen: None,
            model_moved: None,
            approval_ms: None,
        };
        let read = || -> HookRecord {
            serde_json::from_slice(&fs::read(dir.path().join("7-s.json")).unwrap()).unwrap()
        };
        record(Some("plan"), "1").write(dir.path()).unwrap();
        record(None, "1").write(dir.path()).unwrap();
        assert_eq!(read().permission_mode.as_deref(), Some("plan"));
        record(Some("default"), "1").write(dir.path()).unwrap();
        assert_eq!(read().permission_mode.as_deref(), Some("default"));
        // Another process under the same pid says nothing of the old one's.
        record(None, "2").write(dir.path()).unwrap();
        assert_eq!(read().permission_mode, None);
    }
}
