//! Project files (`vendetta.toml`) as the worker lists them (`project_files`):
//! each file's state, its declared agents and schedules, and what waits for
//! the owner's approval.
use serde::{Deserialize, Serialize};

/// What the reconciler last saw of each project file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileStatus {
    /// The project's root: its repository's main checkout, or a container
    /// project's clone.
    pub folder: String,
    /// The other worker that runs it, whose folder that is; absent for this
    /// one's. Calls about the file name it as `at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// Its project's record id, by which it is trusted.
    #[serde(default)]
    pub id: String,
    /// The default branch it is read from, as `REMOTE/BRANCH`, or the local
    /// branch of a repository with no remote.
    #[serde(default)]
    pub branch: String,
    /// Its project's name: its record's, which follows a rename; a
    /// sandbox project's is its record's too, not its sandbox's.
    pub project: String,
    /// The project the worker checked the file as, which approving checks
    /// it as again: never on the wire.
    #[serde(skip)]
    pub checked_as: String,
    /// `untrusted`, `invalid`, `missing`, or `trusted`.
    #[serde(deserialize_with = "file_state")]
    pub state: Known,
    /// Whether its folder is trusted. A file that does not check is
    /// `untrusted` with an `error` in an untrusted folder, which nobody can
    /// trust until it checks, and `invalid` in a trusted one, which the owner
    /// can untrust; `missing` is always trusted.
    pub trusted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// How the file reads that the owner should know, such as a container
    /// project's `project` ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The file's content hash, which trusting and approving take back.
    pub hash: String,
    pub agents: Vec<AgentStatus>,
    pub schedules: Vec<ScheduleStatus>,
    /// The owner's installed workflows it names (`workflows`), in its order:
    /// they apply to its project once approved, as its agents do.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workflows: Vec<String>,
    /// Agents, schedules, and workflows added to a trusted file that wait for the
    /// owner's approval.
    pub pending: Vec<Pending>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pending {
    /// `agent`, `schedule`, or `workflow` (a name the file added to its
    /// `workflows`, with no detail).
    #[serde(deserialize_with = "item_kind")]
    pub kind: Known,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<ScheduleStatus>,
}

impl Pending {
    pub fn agent(agent: AgentStatus) -> Self {
        Self {
            kind: "agent",
            id: agent.id.clone(),
            agent: Some(agent),
            schedule: None,
        }
    }

    pub fn schedule(schedule: ScheduleStatus) -> Self {
        Self {
            kind: "schedule",
            id: schedule.id.clone(),
            agent: None,
            schedule: Some(schedule),
        }
    }

    pub fn workflow(name: String) -> Self {
        Self {
            kind: "workflow",
            id: name,
            agent: None,
            schedule: None,
        }
    }
}

/// A file schedule as the owner decides on it: when and what it starts, but
/// not its prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduleStatus {
    /// Its id in the file.
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// The declared agent it prompts; else it starts `provider`, new each run
    /// or reusing its first run's conversation, in `cwd`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub provider: String,
    pub reuse: bool,
    /// The folder it starts in, absolute: the file's `cwd` resolved inside
    /// the project folder. Absent when it prompts a declared agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentStatus {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `running`, `starting`, `waiting`, `waiting_place` (no place matches
    /// its `on`), `paused`, `idle_stopped`, `failed`, `superseded`,
    /// `awaiting_approval`, or `untrusted`.
    #[serde(deserialize_with = "agent_state")]
    pub state: Known,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// The id of its declared manager in the same file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// It leads a team.
    pub manages: bool,
    /// Where it runs: `host` or a sandbox's name; absent until placed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
}

/// A value from a fixed set, which a client reads back as one of them.
pub type Known = &'static str;

/// One of `known`, as the listing names it: a client reads back exactly
/// the values the worker writes, and refuses any other.
fn one_of<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
    known: &[&'static str],
) -> std::result::Result<&'static str, D::Error> {
    let value = String::deserialize(deserializer)?;
    known
        .iter()
        .find(|known| **known == value)
        .copied()
        .ok_or_else(|| {
            serde::de::Error::custom(format!("unknown {value:?}, expected one of {known:?}"))
        })
}

fn file_state<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<&'static str, D::Error> {
    one_of(
        deserializer,
        &["untrusted", "invalid", "missing", "trusted"],
    )
}

fn agent_state<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<&'static str, D::Error> {
    one_of(
        deserializer,
        &[
            "running",
            "starting",
            "waiting",
            "waiting_place",
            "paused",
            "idle_stopped",
            "failed",
            "superseded",
            "awaiting_approval",
            "untrusted",
        ],
    )
}

fn item_kind<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<&'static str, D::Error> {
    one_of(deserializer, &["agent", "schedule", "workflow"])
}

/// A `project_files` reply.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "ProjectFileListing")]
pub struct Listing {
    pub files: Vec<FileStatus>,
}

impl AgentStatus {
    pub fn shown_name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

impl FileStatus {
    /// The agent's name as the file declares it, else its id.
    pub fn name_of(&self, id: &str) -> String {
        self.agents
            .iter()
            .find(|agent| agent.id == id)
            .map(|agent| agent.shown_name().to_owned())
            .unwrap_or_else(|| id.to_owned())
    }
}
