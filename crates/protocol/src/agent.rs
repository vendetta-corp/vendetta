//! Agent identity, state, readiness, sandbox, and sharing wire types.

use crate::ProviderId;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use vendetta_app_wire::{SandboxState, StaleBuild};

/// Readiness of a newly resumed agent for accepting a prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumedReadiness {
    /// Ready to accept input.
    Ready,
    /// Still starting up (e.g. `unknown` / `unknown_state`); keep polling until deadline.
    Pending,
    /// Real refusal that will not clear on its own (approval, question pending, or busy turn).
    Blocked(String),
}

/// Evaluates whether a resumed agent is ready for input based on its listed
/// state and a `read_agent(..., lines: 1, check_input: true)` response.
pub fn resumed_agent_readiness(
    state: State,
    question_pending: bool,
    allow_running: bool,
    checked: &Value,
    expected_id: &str,
) -> Result<ResumedReadiness> {
    ensure!(
        checked["id"] == expected_id && checked["untrusted"] == true,
        "Invalid resumed readiness inspection"
    );
    if state == State::Approval {
        return Ok(ResumedReadiness::Blocked("approval".into()));
    }
    if question_pending {
        return Ok(ResumedReadiness::Blocked("question_pending".into()));
    }
    match checked["input_blocked_reason"].as_str() {
        Some(reason @ ("approval" | "question_pending")) => {
            return Ok(ResumedReadiness::Blocked(reason.into()));
        }
        Some("working") if !allow_running => {
            return Ok(ResumedReadiness::Blocked("working".into()));
        }
        _ => {}
    }
    let state_ok = match state {
        State::Idle | State::Input => true,
        State::Running => allow_running,
        _ => false,
    };
    if state_ok && checked["input_ready"] == true && checked["input_blocked_reason"].is_null() {
        return Ok(ResumedReadiness::Ready);
    }
    if state == State::Running && !allow_running {
        return Ok(ResumedReadiness::Blocked("working".into()));
    }
    Ok(ResumedReadiness::Pending)
}

/// What a live agent is doing, as the status icons and ranking use it.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Input,
    Approval,
    /// Its turn ended on its provider's usage limit; it waits for the reset
    /// (`limit_resets_ms` where its harness knows when).
    Limited,
    Idle,
    #[default]
    Unknown,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "RUNNING",
            Self::Input => "WAITING",
            Self::Approval => "APPROVAL",
            Self::Limited => "LIMITED",
            Self::Idle => "IDLE",
            Self::Unknown => "UNKNOWN",
        }
    }
    pub fn priority(self) -> u8 {
        match self {
            Self::Approval => 0,
            Self::Input => 1,
            Self::Running => 2,
            Self::Limited => 3,
            Self::Idle => 4,
            Self::Unknown => 5,
        }
    }
}

/// An agent the worker found in a pane, as panes carry it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    pub provider: ProviderId,
    pub title: String,
    pub pid: u32,
    pub session_id: String,
    pub state: State,
    pub question_pending: bool,
    pub detail: String,
    pub updated_ms: i64,
    pub source: String,
    pub cwd: String,
    /// When its native bridge last reported, while it reports no more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_stale_ms: Option<i64>,
    /// While [`State::Limited`]: when its usage limit resets, where known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_resets_ms: Option<i64>,
    /// Its last turn ended on its provider refusing its login, until another
    /// turn starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_failed: Option<AuthFailed>,
    /// While it reads running only for background work its ended turn left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<BackgroundWork>,
    /// The commands, watchers, servers and other tasks it runs in the background
    /// now, in a turn or after it; not its sub-agents. `read_agent_jobs` tells of
    /// them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub running_jobs: u32,
    /// While it runs a turn: when that turn began, kept through approvals and
    /// questions, by the worker; never while running only for background work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_started_ms: Option<i64>,
    /// Its harness's permission mode (`default`, `plan`, …) as it reports it,
    /// for the composer; absent where the harness reports none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// When the model or effort its next prompt runs with last changed, or its
    /// context was compacted, as its harness says: `agent_info` tells of them, read
    /// again when this moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice_ms: Option<i64>,
    /// While it compacts its conversation, as its harness says: when that began,
    /// whatever its state reads meanwhile. What was said stays as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacting_ms: Option<i64>,
    /// It runs without a terminal.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub headless: bool,
}

pub(crate) fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// A turn that ended on the provider refusing the login, as its harness
/// reports it.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
pub struct AuthFailed {
    /// The login its harness keeps changed after the process started: a new
    /// process of the same build would read it.
    #[serde(default)]
    pub login_renewed: bool,
}

/// Background work that keeps an agent's ended turn reading running: how many
/// jobs, other than servers, and when the turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BackgroundWork {
    pub jobs: u32,
    pub since_ms: i64,
}

/// Where a linked window shows an agent's pane. One entry per tmux session
/// that contains the window.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Placement {
    pub tmux_session_id: String,
    pub project: String,
    pub window_index: u32,
    pub window_name: String,
}

/// How long after a Stop an agent that has not exited is offered Force stop.
pub const FORCE_STOP_AFTER_MS: i64 = 10_000;

/// The agent beneath an idle manager that says what its team does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TeamMember {
    /// Its conversation; absent when the reader cannot reach it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// `running` at work, `approval` or `input` waiting on a person.
    pub state: State,
    /// Its name with what it does or needs, ready to show: `Docs needs a sign-in`.
    pub text: String,
}

/// A `list_agents` entry, as every client reads it. Other fields are ignored;
/// fields added later default when an older core omits them, and an optional
/// part a client cannot read, from a worker of another build, is left out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentInfo {
    /// Its handle, valid only on the connection that listed it.
    #[serde(default)]
    pub id: String,
    pub provider: ProviderId,
    /// The provider's session; empty until the provider names one.
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub state: State,
    /// 0 for a sandbox's or another person's agent.
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub process_key: String,
    #[serde(default)]
    pub project: String,
    /// Its project's record id (`list_projects`); empty from a worker that
    /// keeps no records.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_id: String,
    /// Its project record's name, which surfaces title the project with;
    /// empty from a worker that keeps no records. `project` is its terminal
    /// session or folder, which differs between two sessions of one project.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_name: String,
    /// The place and checkout its cwd is in, by which surfaces group a
    /// project's agents; absent in Chats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<crate::rpc::projects::CheckoutRef>,
    /// The branch its checkout has out (a detached one's short commit);
    /// empty in Chats or when unread.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    #[serde(default)]
    pub pane: String,
    #[serde(default)]
    pub window: String,
    #[serde(default)]
    pub updated_ms: i64,
    #[serde(default)]
    pub tmux_session_id: String,
    /// Shown in a pane Vendetta launched; unknown counts as managed, for the
    /// worker to decide.
    #[serde(default = "unknown_is_managed")]
    pub managed: bool,
    #[serde(default)]
    pub pane_index: u32,
    #[serde(default)]
    pub window_index: u32,
    #[serde(default)]
    pub window_name: String,
    /// Every session that shows this pane, ordered by session ID.
    #[serde(default)]
    pub sessions: Vec<Placement>,
    /// It is the Master: the agent in Chats that runs in the Master's folder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub master: bool,
    /// Its alerts reach the owner nowhere, or its manager instead.
    #[serde(default)]
    pub muted: bool,
    /// Its conversation, by which teams name it.
    #[serde(default)]
    pub conversation_key: String,
    /// The process keys its conversation was listed by before it had a
    /// session, oldest first: links made then name it by one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub early_keys: Vec<String>,
    /// Its process key named another conversation first, or may name either
    /// of two: links by it don't open this one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub process_key_spent: bool,
    /// It waits at its harness's own sign-in or first setup, which only the
    /// owner can complete.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owner_only: bool,
    /// It manages a team.
    #[serde(default)]
    pub manager: bool,
    /// Its managers' conversations, oldest first; empty in no team.
    #[serde(default)]
    pub managers: Vec<String>,
    /// An idle manager with an agent beneath it, at any depth, still at work;
    /// one waiting on a person is not.
    #[serde(default)]
    pub team_working: bool,
    /// On an idle manager: the agent beneath it to name for its team, one
    /// waiting on a person before one at work.
    #[serde(
        default,
        deserialize_with = "crate::rpc::lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub team_member: Option<TeamMember>,
    /// On a manager: its replies to team updates alert the owner as any
    /// reply does (the effective setting, its own else the global one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_updates: Option<bool>,
    /// The project sandbox it runs in; absent for the host's own agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<Sandbox>,
    /// Another worker of the coordinator runs it (docs/protocol.md,
    /// "Routing"); absent for this worker's own. Its `pid` and panes are
    /// that worker's, never this one's: the top-level ones are empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<AgentWorker>,
    /// Another person shares it with this one; absent for one's own agents.
    #[serde(
        default,
        deserialize_with = "crate::rpc::lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub shared: Option<Shared>,
    /// Who this person shares it with; empty for an unshared or received one.
    #[serde(
        default,
        deserialize_with = "crate::rpc::lenient",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub shares: Vec<ShareGiven>,
    #[serde(default)]
    pub cwd: std::path::PathBuf,
    /// It asks a question the owner has not answered.
    #[serde(default)]
    pub question_pending: bool,
    /// Its provider has reported nothing since it started.
    #[serde(default)]
    pub starting: bool,
    /// When a Stop's SIGTERM reached this process, while it has not exited:
    /// after [`FORCE_STOP_AFTER_MS`], surfaces offer Force stop (`kill_agent`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopping_ms: Option<i64>,
    /// When its conversation was created: the first time its worker saw it,
    /// its transcript's creation where it has one, else its process's start;
    /// the same across restarts and resumes. Absent when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_ms: Option<i64>,
    /// When its native bridge last reported, while it reports no more: its
    /// state reads unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_stale_ms: Option<i64>,
    /// While `limited`: when its provider's usage limit resets, where its
    /// harness knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_resets_ms: Option<i64>,
    /// Its last turn ended on its provider refusing its login.
    #[serde(
        default,
        deserialize_with = "crate::rpc::lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub auth_failed: Option<AuthFailed>,
    /// It runs an older build of its harness than a launch starts now:
    /// surfaces offer Restart (`restart_agent`).
    #[serde(
        default,
        deserialize_with = "crate::rpc::lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub stale_build: Option<StaleBuild>,
    /// While it reads running only for background work its ended turn left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<BackgroundWork>,
    /// The commands, watchers, servers and other tasks it runs in the background
    /// now, in a turn or after it; not its sub-agents. `read_agent_jobs` tells of
    /// them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub running_jobs: u32,
    /// While it runs a turn: when that turn began, kept through approvals and
    /// questions, by the worker; never while running only for background work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_started_ms: Option<i64>,
    /// Its harness's permission mode (`default`, `plan`, …) as it reports it,
    /// for the composer; absent where the harness reports none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    /// Its worker saves a message sent with a `request` before it gives it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub saves_messages: bool,
    /// It saves messages with `recordings` too, before they are transcribed.
    #[serde(default)]
    pub saves_voice: bool,
    /// In a sandbox: a message is given to it under the id its host's log has
    /// (`send_message`'s `given`), so that the host saves it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub takes_given: bool,
    /// When the model or effort its next prompt runs with last changed, or its
    /// context was compacted, as its harness says: `agent_info` tells of them, read
    /// again when this moves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice_ms: Option<i64>,
    /// While it compacts its conversation, as its harness says: when that began,
    /// whatever its state reads meanwhile. What was said stays as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacting_ms: Option<i64>,
    /// It runs without a terminal.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub headless: bool,
    /// The launch that started it, while its pane is Vendetta's.
    #[serde(default)]
    pub launch_token: Option<String>,
    /// The id of the chat it was started for (`create_agent`'s `chat`), carried
    /// by its process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    /// The terminal that shows it.
    #[serde(default)]
    pub server_key: Option<String>,
    /// The owner keeps its conversation from auto-delete.
    #[serde(default)]
    pub kept: bool,
    /// Its conversation goes once idle for `[auto_delete] ephemeral_after`.
    #[serde(default)]
    pub ephemeral: bool,
    /// Supervised plugins' annotations (`annotate_agents`), by plugin, then key:
    /// a bool, an i64, or a text. [`RELOAD_PENDING`] is read from any plugin.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub annotations:
        std::collections::BTreeMap<String, std::collections::BTreeMap<String, serde_json::Value>>,
    /// Its worker's message log's name of its chat; absent while the log has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_chat: Option<String>,
    /// When auto-delete will remove its stopped conversation.
    #[serde(default)]
    pub deletes_ms: Option<i64>,
    /// The owner deleted it while its worker was off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletion: Option<crate::rpc::deletions::DeletionAsked>,
    /// The picture the `draws_pictures` plugin drew for its conversation, a
    /// `gen-` ID; none while no enabled plugin draws them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    /// Its turn, running or the one that ended last, is quiet: its final
    /// reply and progress notify no one.
    #[serde(default)]
    pub quiet: bool,
    /// Its quiet turn is a quiet schedule's run, not a team update's: its
    /// reply is no routine one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet_schedule: bool,
    /// Its quiet turn is a group chat's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet_group: bool,
    /// The agent flagged that turn for the owner (`notify_reply`): its final
    /// reply rings.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flagged: bool,
    /// A team member idle with nothing to do past `[teams] idle_after`: when
    /// that idle stretch began, in Unix milliseconds. Its managers are told
    /// once; the Overview marks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_member_ms: Option<i64>,
    /// The project file that declares it.
    #[serde(
        default,
        deserialize_with = "crate::rpc::lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub declared: Option<Declared>,
}

fn unknown_is_managed() -> bool {
    true
}

/// The `vendetta.toml` that declares an agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Declared {
    /// The project folder.
    pub folder: String,
    /// The worker that runs the file, as `project_files` names it.
    #[serde(
        default,
        deserialize_with = "crate::rpc::lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub worker: Option<String>,
    /// Its id in the file.
    pub id: String,
    #[serde(default, deserialize_with = "crate::rpc::lenient")]
    pub paused: bool,
    /// Stopped while idle: a prompt, schedule, or team update starts it.
    #[serde(default, deserialize_with = "crate::rpc::lenient")]
    pub idle_stopped: bool,
    /// Why it failed: `crash_loop`, `start_uncertain` or `conversation_gone`.
    #[serde(
        default,
        deserialize_with = "crate::rpc::lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub failed: Option<String>,
}

/// Whether the sharer's worker answers.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SharedState {
    #[default]
    Linked,
    /// The entry shows the last state reported, and writes are refused.
    Unreachable,
}

/// A received share, on the entry of an agent another person shares.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Shared {
    /// The sharer's display name.
    pub by: String,
    /// The sharer's person name, the one in this entry's peer keys.
    pub person: String,
    /// The sharer's own conversation key.
    pub key: String,
    pub state: SharedState,
}

/// A given share, on the sharer's own entry: its project shared with one
/// person, in full.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct ShareGiven {
    pub id: String,
    /// The person's name.
    pub person: String,
    /// Their display name.
    pub name: String,
}

/// Another worker's agent, as this worker lists it through the coordinator.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentWorker {
    /// The worker's id at the coordinator.
    pub id: String,
    pub name: String,
    /// The process and panes on that worker: shown, never acted on here.
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub pane: String,
    #[serde(default)]
    pub window: String,
    #[serde(default)]
    pub session: String,
}

/// A sandbox agent's place, in the sandbox's own terms. Its entry's `pid` is 0
/// and its host tmux fields are empty: `pid`, `pane`, `window`, and `session`
/// here are the sandbox's own, meaningless on the host, and `host_pane` is the
/// host pane attached to the sandbox's tmux, which navigation selects first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Sandbox {
    pub name: String,
    /// One this client does not know reads unreachable.
    #[serde(deserialize_with = "unknown_unreachable")]
    pub state: SandboxState,
    pub pid: u32,
    pub pane: String,
    pub window: String,
    pub session: String,
    pub host_pane: Option<String>,
}

fn unknown_unreachable<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<SandboxState, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or(SandboxState::Unreachable))
}

/// The annotation key, from any plugin, that says a session reloads for new
/// tools once idle: `true` in any plugin's annotations is pending.
pub const RELOAD_PENDING: &str = "reload_pending";

/// The annotation keys, from any plugin, that name a conversation's current
/// change: its `vendetta://` link and its title. Team updates carry them on
/// the member's finished turn.
pub const CHANGE: &str = "change";
pub const CHANGE_TITLE: &str = "change_title";
/// The annotation key, beside [`CHANGE`], naming that change's pull request
/// URL: a final reply linking it gets the change's link after it.
pub const CHANGE_PR: &str = "change_pr";

impl AgentInfo {
    /// Whether `key` names its conversation now, or did before it had a session.
    pub fn was_listed_as(&self, key: &str) -> bool {
        self.conversation_key == key || self.early_keys.iter().any(|early| early == key)
    }

    /// It reloads for new tools once idle: some plugin annotates it
    /// [`RELOAD_PENDING`].
    pub fn reload_pending(&self) -> bool {
        self.annotations
            .values()
            .any(|keys| keys.get(RELOAD_PENDING) == Some(&serde_json::Value::Bool(true)))
    }

    /// Its pane where it runs, `session:window.pane`, as a launch or resume
    /// receipt's `target` names it: another worker's agent has its own there.
    pub fn target(&self) -> String {
        let (session, window, pane) = match &self.worker {
            Some(worker) => (&worker.session, &worker.window, &worker.pane),
            None => (&self.tmux_session_id, &self.window, &self.pane),
        };
        format!("{session}:{window}.{pane}")
    }

    /// The placements to rank: each linked session, or the entry's own.
    pub fn placements(&self) -> Vec<Placement> {
        if self.sessions.is_empty() {
            vec![Placement {
                tmux_session_id: self.tmux_session_id.clone(),
                project: self.project.clone(),
                window_index: self.window_index,
                window_name: self.window_name.clone(),
            }]
        } else {
            self.sessions.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_sandbox_agent_entry_parses_with_pid_zero_and_no_host_pane() {
        let entry = json!({
            "provider": "claude", "title": "groceries", "state": "idle", "pid": 0,
            "process_key": "vendetta:machine:v1/9:groceries/5:inner", "pane": "", "window": "",
            "tmux_session_id": "", "sessions": [],
            "sandbox": {"name": "groceries", "state": "unreachable", "pid": 170,
                "pane": "%1", "window": "@1", "session": "$0", "host_pane": null}
        });
        let agent: AgentInfo = serde_json::from_value(entry).unwrap();
        let sandbox = agent.sandbox.clone().unwrap();
        assert_eq!(agent.pid, 0);
        assert_eq!(sandbox.state, SandboxState::Unreachable);
        assert_eq!(sandbox.pid, 170);
        assert_eq!(sandbox.host_pane, None);
        let local: AgentInfo =
            serde_json::from_value(json!({"provider": "codex", "pid": 42})).unwrap();
        assert_eq!(local.sandbox, None);
        assert!(
            serde_json::to_value(&local)
                .unwrap()
                .get("sandbox")
                .is_none()
        );
        assert_eq!(
            serde_json::to_value(&agent).unwrap()["sandbox"]["state"],
            "unreachable"
        );
    }
}

#[cfg(test)]
mod reload_tests {
    use super::AgentInfo;
    use serde_json::json;

    fn agent(annotations: serde_json::Value) -> AgentInfo {
        serde_json::from_value(json!({"provider": "claude", "title": "t", "state": "idle",
            "pid": 1, "project": "p", "pane": "", "window": "", "updated_ms": 0,
            "tmux_session_id": "", "annotations": annotations}))
        .unwrap()
    }

    #[test]
    fn reload_pending_is_any_plugins_true_mark() {
        assert!(!agent(json!({})).reload_pending());
        assert!(
            agent(json!({"x": {"label": "a"}, "y": {"reload_pending": true}})).reload_pending()
        );
        assert!(!agent(json!({"y": {"reload_pending": 1}})).reload_pending());
    }
}
