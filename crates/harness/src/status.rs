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
    pub session_id: String,
    pub state: State,
    #[serde(default)]
    pub activity: Option<Activity>,
    #[serde(default)]
    pub question_pending: Option<bool>,
    pub detail: String,
    /// When the observed state last changed.
    pub updated_ms: i64,
    /// The agent's working directory and terminal variables
    /// ([`vendetta_protocol::process::terminal_variables`]) as its hook ran: where the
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
    /// A shell or watcher the agent waits on: one it moved to the background
    /// while waiting for it, or a watch with a deadline. A dev server or a
    /// watch with none is not waited on.
    #[serde(default)]
    pub waited: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Whether it keeps the session working after its turn ended: sub-agents
    /// and tasks always; shells and watchers only while the agent waits on them.
    pub fn keeps_working(&self) -> bool {
        match self.kind {
            BackgroundKind::Subagent | BackgroundKind::Task | BackgroundKind::Other => true,
            BackgroundKind::Shell | BackgroundKind::Monitor => self.waited,
        }
    }
    pub fn valid(&self) -> bool {
        !self.id.is_empty() && self.id.len() <= 128 && !self.id.chars().any(char::is_control)
    }
}

/// The detail a record shows while background work keeps its ended turn working.
pub const BACKGROUND_DETAIL: &str = "Waiting on background work";

/// The state a record shows: a turn that ended (idle, or done and ready for the
/// owner, with no question) while background work that keeps it working still
/// runs reads running, so neither the owner nor a manager hears it finished
/// until that work ends.
pub fn shown_state(state: State, question: bool, detail: &str, background: &[Background]) -> State {
    let ended = match state {
        State::Idle => true,
        State::Input => !question && Activity::of(state, detail) == Activity::Completed,
        _ => false,
    };
    if ended && background.iter().any(Background::keeps_working) {
        State::Running
    } else {
        state
    }
}

impl HookRecord {
    /// Writes the record into `directory` whole, replacing the agent's last
    /// record of the same conversation.
    pub fn write(&self, directory: &Path) -> Result<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let destination = directory.join(format!("{}-{}.json", self.pid, self.session_id));
        let temporary = directory.join(format!(".{}-{}.tmp", self.pid, std::process::id()));
        vendetta_protocol::write_atomic(
            &temporary,
            &destination,
            &serde_json::to_vec(self)?,
            vendetta_protocol::Atomic::UNSYNCED,
        )
    }

    /// The record as shown ([`shown_state`]).
    pub fn background_shown(mut self) -> Self {
        let question = self.question_pending == Some(true);
        let shown = shown_state(self.state, question, &self.detail, &self.background);
        if shown != self.state {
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

    fn work(kind: BackgroundKind, waited: bool) -> Background {
        Background {
            id: "b".into(),
            kind,
            waited,
        }
    }

    #[test]
    fn background_work_keeps_an_ended_turn_running() {
        let agent = [work(BackgroundKind::Subagent, false)];
        let server = [work(BackgroundKind::Shell, false)];
        let build = [work(BackgroundKind::Shell, true)];
        let watch = [work(BackgroundKind::Monitor, false)];
        assert_eq!(shown_state(State::Idle, false, "", &agent), State::Running);
        assert_eq!(shown_state(State::Idle, false, "", &build), State::Running);
        assert_eq!(shown_state(State::Idle, false, "", &server), State::Idle);
        assert_eq!(shown_state(State::Idle, false, "", &watch), State::Idle);
        assert_eq!(shown_state(State::Idle, false, "", &[]), State::Idle);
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
            session_id: "s".into(),
            state: State::Input,
            activity: Some(Activity::Completed),
            question_pending: Some(false),
            detail: detail.into(),
            updated_ms: 1,
            cwd: String::new(),
            terminal: Vec::new(),
            heartbeat_ms: 0,
            stale: false,
            background: vec![work(BackgroundKind::Task, false)],
        };
        let shown = record("Turn complete · ready for you").background_shown();
        assert_eq!(
            (shown.state, shown.activity, shown.detail.as_str()),
            (State::Running, Some(Activity::Working), BACKGROUND_DETAIL)
        );
        let unknown: Background =
            serde_json::from_str(r#"{"id":"x","kind":"something_new"}"#).unwrap();
        assert_eq!(unknown.kind, BackgroundKind::Other);
        assert!(unknown.keeps_working());
    }
}
