//! Recorded agent activity as the worker's history lists it: each
//! conversation's last event, by process and provider session.
use crate::{State, agent::Agent, pane::Pane};
use serde::{Deserialize, Serialize};

/// How a project sandbox's entries name their server: this, then the sandbox.
pub const SANDBOX_SERVER: &str = "vendetta-sandbox:";
/// The `server` of another worker's entry, followed by its id: only its
/// chats here are this worker's to delete.
pub const WORKER_SERVER: &str = "vendetta-worker:";

/// Whether an agent in `input` asks the owner something: an open question,
/// or input other than a finished turn. omp and Antigravity end each turn in
/// `input`, ready for the owner and asking nothing.
pub fn asks(question_pending: bool, detail: &str) -> bool {
    question_pending || Activity::of(State::Input, detail) != Activity::Completed
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Activity {
    Started,
    Working,
    Input,
    Approval,
    Completed,
    Limited,
    Interrupted,
    Stopped,
    Error,
    Detected,
}

impl Activity {
    pub fn of(state: State, detail: &str) -> Self {
        match state {
            State::Running => Self::Working,
            State::Approval => Self::Approval,
            State::Limited => Self::Limited,
            State::Input if detail.starts_with("Turn complete") => Self::Completed,
            State::Input if detail.starts_with("Agent error") => Self::Error,
            State::Input => Self::Input,
            State::Idle if detail == "Session ended" => Self::Stopped,
            State::Idle if detail == "Interrupted" => Self::Interrupted,
            State::Idle => Self::Started,
            State::Unknown => Self::Detected,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Working => "started working",
            Self::Input => "asked for input",
            Self::Approval => "asked for permission",
            Self::Completed => "completed · ready for you",
            Self::Limited => "hit its usage limit",
            Self::Interrupted => "interrupted",
            Self::Stopped => "stopped",
            Self::Error => "reported an error",
            Self::Detected => "detected",
        }
    }
    pub fn attention(self) -> bool {
        matches!(
            self,
            Self::Input | Self::Approval | Self::Completed | Self::Limited | Self::Error
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Entry {
    /// The sandbox boot the process ran in.
    pub boot: String,
    /// The tmux server that showed it, empty outside tmux.
    pub server: String,
    /// Proven ownership of this observed process's native agent pane.
    #[serde(default)]
    pub managed: bool,
    pub pane: String,
    pub tmux_session: String,
    pub provider: String,
    pub pid: u32,
    pub process_start: String,
    pub session_id: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub session_file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_profile_id: Option<String>,
    #[serde(skip)]
    pub exited: bool,
    pub state: State,
    #[serde(default)]
    pub activity: Option<Activity>,
    /// Absent from a stopped sandbox's entries, which the host keeps as metadata only.
    #[serde(default)]
    pub detail: String,
    /// Work its ended turn left running in the background, as a harness that
    /// journals its own turns writes it (omp): its manager hears the turn
    /// finished with it still running.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub background: Vec<serde_json::Value>,
    /// The harness's own ids of how the turn ended, or of each question or
    /// approval that waits: the worker tells of each once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
    pub updated_ms: i64,
    pub title: String,
    pub project: String,
    pub tab: String,
}

impl Entry {
    /// Process identity stays stable across linked sessions and conversation renames.
    pub fn agent_key(&self) -> (String, String, u32, String) {
        (
            self.boot.clone(),
            self.provider.clone(),
            self.pid,
            self.process_start.clone(),
        )
    }

    pub fn matches_pane(&self, pane: &Pane<Agent>) -> bool {
        !self.exited
            && !pane.dead
            && pane.server == self.server
            && pane.id == self.pane
            && pane.session == self.tmux_session
            && pane.agents.iter().any(|agent| {
                agent.pid == self.pid
                    && agent.provider == self.provider
                    && (self.session_id.is_empty() || agent.session_id == self.session_id)
            })
    }
    pub fn activity(&self) -> Activity {
        self.activity
            .unwrap_or_else(|| Activity::of(self.state, &self.detail))
    }
    /// A finished turn that left background work running, servers aside.
    pub fn early(&self) -> bool {
        self.activity() == Activity::Completed && self.background_jobs() > 0
    }
    pub fn background_jobs(&self) -> usize {
        self.background
            .iter()
            .filter(|work| work["serving"] != true)
            .count()
    }
    pub fn same_process(&self, other: &Self) -> bool {
        self.boot == other.boot
            && self.provider == other.provider
            && self.pid == other.pid
            && self.process_start == other.process_start
    }
    pub fn same_agent(&self, other: &Self) -> bool {
        self.same_process(other) && self.session_id == other.session_id
    }
    pub fn same_conversation(&self, other: &Self) -> bool {
        self.provider == other.provider
            && if !self.session_id.is_empty() && !other.session_id.is_empty() {
                self.session_id == other.session_id
            } else {
                !self.session_file.is_empty() && self.session_file == other.session_file
            }
    }
    pub fn fill_metadata(&mut self, saved: &Self) {
        if !self.session_id.is_empty()
            && !saved.session_id.is_empty()
            && self.session_id != saved.session_id
        {
            return;
        }
        if self.same_process(saved)
            && !self.process_start.is_empty()
            && self.server == saved.server
            && self.pane == saved.pane
            && self.tmux_session == saved.tmux_session
        {
            self.managed |= saved.managed;
        }
        if self.session_profile_id.is_none() {
            self.session_profile_id
                .clone_from(&saved.session_profile_id);
        }
        for (field, value) in [
            (&mut self.session_id, &saved.session_id),
            (&mut self.title, &saved.title),
            (&mut self.project, &saved.project),
            (&mut self.tab, &saved.tab),
            (&mut self.cwd, &saved.cwd),
            (&mut self.session_file, &saved.session_file),
        ] {
            if field.is_empty() {
                field.clone_from(value);
            }
        }
    }

    /// The project sandbox this conversation ran in, when it ran in one.
    pub fn sandbox(&self) -> Option<&str> {
        self.server
            .strip_prefix(SANDBOX_SERVER)
            .filter(|name| crate::valid_sandbox_name(name))
    }

    /// The conversation key teams, mutes, and chats name it by.
    pub fn conversation(&self) -> String {
        let key = crate::conversation_key(
            &self.boot,
            &self.provider,
            self.pid,
            &self.process_start,
            &self.session_id,
        );
        self.in_sandbox(key)
    }

    /// Whether [`Self::conversation`] is `key`, with no key built for an
    /// entry whose session, or process start, the key does not hold.
    pub fn is_conversation(&self, key: &str) -> bool {
        let telltale = if self.session_id.is_empty() {
            &self.process_start
        } else {
            &self.session_id
        };
        (telltale.is_empty() || key.contains(telltale.as_str())) && self.conversation() == key
    }

    /// The process key; a sandbox's entry's, wrapped with its name.
    pub fn process(&self) -> String {
        let key = crate::process_key(&self.boot, &self.provider, self.pid, &self.process_start);
        self.in_sandbox(key)
    }

    /// The worker this conversation runs on, when it is another's.
    pub fn worker(&self) -> Option<&str> {
        self.on_worker().map(|(id, _)| id)
    }

    /// The other worker it runs on, and that worker's sandbox it runs in.
    fn on_worker(&self) -> Option<(&str, Option<&str>)> {
        let server = self.server.strip_prefix(WORKER_SERVER)?;
        let (id, sandbox) = match server.split_once('/') {
            Some((id, sandbox)) => (id, Some(sandbox.strip_prefix(SANDBOX_SERVER)?)),
            None => (server, None),
        };
        (crate::rpc::coordinator::valid_worker_id(id)
            && sandbox.is_none_or(crate::valid_sandbox_name))
        .then_some((id, sandbox))
    }

    /// Whether it ran in a sandbox or on another worker: its process and
    /// history are theirs.
    pub fn elsewhere(&self) -> bool {
        self.sandbox().is_some() || self.worker().is_some()
    }

    fn in_sandbox(&self, key: String) -> String {
        let (worker, sandbox) = match self.on_worker() {
            Some((id, sandbox)) => (Some(id), sandbox),
            None => (None, self.sandbox()),
        };
        let key = match sandbox {
            Some(name) => crate::sandbox_key(name, &key).unwrap_or(key),
            None => key,
        };
        match worker {
            Some(id) => crate::worker_key(id, &key).unwrap_or(key),
            None => key,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(session_id: &str) -> Entry {
        serde_json::from_value(serde_json::json!({
            "boot": "b", "server": "", "pane": "", "tmux_session": "", "provider": "claude",
            "pid": 7, "process_start": "70", "session_id": session_id, "state": "idle",
            "updated_ms": 1, "title": "", "project": "", "tab": "",
        }))
        .unwrap()
    }

    #[test]
    fn a_conversation_is_matched_without_building_keys_that_cannot_match() {
        for session in ["s1", ""] {
            let one = entry(session);
            assert!(one.is_conversation(&one.conversation()));
            assert!(!one.is_conversation(&entry("s2").conversation()));
        }
        assert!(!entry("").is_conversation(&entry("s1").conversation()));
    }
}
