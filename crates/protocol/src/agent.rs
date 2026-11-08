use crate::Provider;
use serde::{Deserialize, Serialize};

/// What a live agent is doing, as the status icons and ranking use it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Input,
    Approval,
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
            Self::Idle => "IDLE",
            Self::Unknown => "UNKNOWN",
        }
    }
    pub fn priority(self) -> u8 {
        match self {
            Self::Approval => 0,
            Self::Input => 1,
            Self::Running => 2,
            Self::Idle => 3,
            Self::Unknown => 4,
        }
    }
}

/// Where a linked window shows an agent's pane. One entry per tmux session
/// that contains the window.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Placement {
    pub tmux_session_id: String,
    pub project: String,
    pub window_index: u32,
    pub window_name: String,
}

/// The fields of a `list_agents` entry that presentation plugins read. Other
/// fields are ignored; fields added later default when an older core omits them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInfo {
    pub provider: Provider,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub state: State,
    pub pid: u32,
    #[serde(default)]
    pub process_key: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub pane: String,
    #[serde(default)]
    pub window: String,
    #[serde(default)]
    pub updated_ms: i64,
    #[serde(default)]
    pub tmux_session_id: String,
    #[serde(default)]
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
    /// Its alerts reach the owner nowhere, or its manager instead.
    #[serde(default)]
    pub muted: bool,
    /// Its conversation, by which teams name it.
    #[serde(default)]
    pub conversation_key: String,
    /// It manages a team.
    #[serde(default)]
    pub manager: bool,
    /// Its manager's conversation, when it is a member of a team.
    #[serde(default)]
    pub managed_by: Option<String>,
    /// The project machine it runs in; absent for the host's own agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<Machine>,
    /// Another person shares it with this one; absent for one's own agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<Shared>,
    /// Who this person shares it with; empty for an unshared or received one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shares: Vec<ShareGiven>,
}

/// What a share lets its person do (docs/protocol.md, "Shares").
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ShareRole {
    /// Reads chats, replies, progress, images, and pages.
    #[default]
    Viewer,
    /// Also prompts, answers, interrupts, and starts agents.
    Collaborator,
}

/// What a share covers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareKind {
    /// One conversation.
    #[default]
    Chat,
    /// Every conversation of one container project, now and later.
    Project,
}

/// Whether the sharer's worker answers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SharedState {
    #[default]
    Linked,
    /// The entry shows the last state reported, and writes are refused.
    Unreachable,
}

/// A received share, on the entry of an agent another person shares.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shared {
    /// The sharer's display name.
    pub by: String,
    /// The sharer's person name, the one in this entry's peer keys.
    pub person: String,
    pub role: ShareRole,
    pub kind: ShareKind,
    /// The sharer's own conversation key, which reference links hash.
    pub key: String,
    pub state: SharedState,
}

/// A given share, on the sharer's own entry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShareGiven {
    pub id: String,
    /// The person's name.
    pub person: String,
    /// Their display name.
    pub name: String,
    pub role: ShareRole,
    pub kind: ShareKind,
}

/// Whether a project machine can be reached, as its agents' entries say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineState {
    /// Its container runs and its link answers.
    #[default]
    Running,
    /// Its container is stopped: its agents are exited until resumed.
    Stopped,
    /// Its container runs but its link is down: the state shown is the last
    /// one reported, and writes are refused.
    Unreachable,
    /// The container runtime cannot be used (missing, daemon gone, denied).
    Unavailable,
}

/// A machine agent's place, in the machine's own terms. Its entry's `pid` is 0
/// and its host tmux fields are empty: `pid`, `pane`, `window`, and `session`
/// here are the machine's own, meaningless on the host, and `host_pane` is the
/// host pane attached to the machine's tmux, which navigation selects first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Machine {
    pub name: String,
    pub state: MachineState,
    pub pid: u32,
    pub pane: String,
    pub window: String,
    pub session: String,
    pub host_pane: Option<String>,
}

impl AgentInfo {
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
    fn a_machine_agent_entry_parses_with_pid_zero_and_no_host_pane() {
        let entry = json!({
            "provider": "claude", "title": "groceries", "state": "idle", "pid": 0,
            "process_key": "muxscope:machine:v1/9:groceries/5:inner", "pane": "", "window": "",
            "tmux_session_id": "", "sessions": [],
            "machine": {"name": "groceries", "state": "unreachable", "pid": 170,
                "pane": "%1", "window": "@1", "session": "$0", "host_pane": null}
        });
        let agent: AgentInfo = serde_json::from_value(entry).unwrap();
        let machine = agent.machine.clone().unwrap();
        assert_eq!(agent.pid, 0);
        assert_eq!(machine.state, MachineState::Unreachable);
        assert_eq!(machine.pid, 170);
        assert_eq!(machine.host_pane, None);
        let local: AgentInfo =
            serde_json::from_value(json!({"provider": "codex", "pid": 42})).unwrap();
        assert_eq!(local.machine, None);
        assert!(
            serde_json::to_value(&local)
                .unwrap()
                .get("machine")
                .is_none()
        );
        assert_eq!(
            serde_json::to_value(&agent).unwrap()["machine"]["state"],
            "unreachable"
        );
    }
}
