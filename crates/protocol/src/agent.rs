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
