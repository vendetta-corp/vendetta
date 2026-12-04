//! Projects as records (docs/protocol.md, "Projects"): one repository, its
//! checkouts on the places this worker can run agents, and the agents in it.
//! A place is [`HOST`], this worker, or a project sandbox's name.

use super::request;
use serde::{Deserialize, Serialize};

/// The place that is this worker itself.
pub const HOST: &str = "host";
/// The built-in project's id: every agent whose cwd is in no repository.
pub const CHATS_ID: &str = "chats";

/// Refusals a launch on a place gives before anything starts.
pub mod refusals {
    /// No record has this id.
    pub const UNKNOWN: &str = "project_unknown";
    /// The project has no checkout there and cannot be cloned there: it has
    /// no remote (a `local:` id), or the person's sandbox gets no git.
    pub const NO_CHECKOUT: &str = "project_no_checkout";
    /// Its remote did not answer from there, or no proxy there serves its host.
    pub const UNREACHABLE: &str = "project_unreachable";
    /// No place has this name.
    pub const PLACE_UNKNOWN: &str = "place_unknown";
    /// Another worker of the coordinator's that does not answer now: not
    /// linked, or its listing failed.
    pub const WORKER_UNREACHABLE: &str = "worker_unreachable";
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutState {
    #[default]
    Present,
    /// Its folder is gone; kept a while for the history that points at it.
    Gone,
}

/// One checkout or worktree of the project's repository on one place.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Checkout {
    /// On another worker of the coordinator's (#39), its id, its `place`
    /// then `WORKER` or `WORKER/SANDBOX` by that worker's name; empty for
    /// this worker's own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub worker: String,
    pub place: String,
    /// Its root, as the place sees it.
    pub path: String,
    #[serde(default)]
    pub seen_ms: i64,
    #[serde(default)]
    pub state: CheckoutState,
    /// A linked worktree, not the repository's main checkout: a start there
    /// takes the main checkout when the place has one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree: bool,
}

impl Checkout {
    /// This worker's own checkout on its host: another worker's names its
    /// worker, whatever its `place` (a worker may be named `host`).
    pub fn own_host(&self) -> bool {
        self.worker.is_empty() && self.place == HOST
    }
}

/// Where an agent runs: its place and the checkout its cwd is in, by which
/// the surfaces group a project's agents.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct CheckoutRef {
    pub place: String,
    pub path: String,
}

/// The project file as last read from the default branch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FileRef {
    /// The default branch, read as `origin/BRANCH` (the local branch for a
    /// `local:` project).
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub commit: String,
    /// The file's blob id; empty when the branch has none.
    #[serde(default)]
    pub blob: String,
    /// As `project_files` reads it: `untrusted`, `invalid`, `missing`, `trusted`.
    #[serde(default)]
    pub state: String,
}

/// A project's record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProjectRecord {
    /// `git:` and its origin's normalized URL, `local:PLACE:DIGEST` for a
    /// repository with no remote or a sandbox's clone, or [`CHATS_ID`].
    pub id: String,
    /// Unique among this worker's projects.
    pub name: String,
    /// 0..11, as `project_colors` gave them.
    #[serde(default)]
    pub color: u32,
    /// Where a launch with no place runs: [`HOST`] unless set.
    #[serde(default = "host")]
    pub default_place: String,
    #[serde(default)]
    pub created_ms: i64,
    #[serde(default)]
    pub checkouts: Vec<Checkout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<FileRef>,
    /// The built-in Chats project.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chats: bool,
    /// A sandbox project's origin, by which a launch makes its sandbox again
    /// once it is gone: its id is the sandbox's own, never its remote's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

fn host() -> String {
    HOST.into()
}

/// What a place is: a host Vendetta runs on, or a project's sandbox.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PlaceKind {
    /// This worker, or another worker of the coordinator's.
    #[default]
    Host,
    /// A project sandbox: a container that runs only its own project.
    Sandbox,
}

/// A place a project's agent could start on, as `list_projects` offers it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PlaceChoice {
    pub place: String,
    #[serde(default)]
    pub kind: PlaceKind,
    /// A sandbox's worker by name; empty for this worker's own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub on: String,
    /// `linux` or `macos`.
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Its checkout there, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<String>,
    /// With no checkout, whether a launch there would clone one.
    #[serde(default)]
    pub clonable: bool,
    /// For the project's own container place not made yet: the hosts a
    /// launch may make it on (`on_host`), besides this host.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<String>,
    /// Why it cannot start there: one of [`refusals`] and its reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One `list_projects` entry.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ListedProject {
    #[serde(flatten)]
    pub record: ProjectRecord,
    /// Its live agents.
    #[serde(default)]
    pub agents: u32,
    #[serde(default)]
    pub places: Vec<PlaceChoice>,
}

impl ListedProject {
    /// Its checkout on this worker that a start here takes, as the worker
    /// picks it: the main checkout over a linked worktree.
    pub fn checkout_here(&self) -> Option<&str> {
        self.places
            .iter()
            .find(|choice| choice.place == HOST)?
            .checkout
            .as_deref()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Projects {
    pub projects: Vec<ListedProject>,
}

/// Every project, the Chats project among them, with where each can start.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListProjects {}

request!(ListProjects = "list_projects" => Projects);

/// Changes a project's record; the owner only. Each field given is set.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectSet {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_place: Option<String>,
}

request!(ProjectSet = "project_set" => ProjectRecord);

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_listed_project_reads_flat_with_its_defaults() {
        let listed: ListedProject = serde_json::from_value(json!({
            "id": "git:https://git.example.dev/owner/repo", "name": "repo",
            "checkouts": [{"place": "host", "path": "/home/u/repo"}],
            "agents": 2,
            "places": [{"place": "host", "os": "linux", "checkout": "/home/u/repo"},
                       {"place": "lab", "os": "linux", "clonable": true}]
        }))
        .unwrap();
        assert_eq!(listed.record.default_place, HOST);
        assert_eq!(listed.record.checkouts[0].state, CheckoutState::Present);
        assert!(listed.places[1].clonable && listed.places[1].checkout.is_none());
        let back = serde_json::to_value(&listed).unwrap();
        assert_eq!(back["name"], "repo");
        assert!(back.get("record").is_none() && back.get("chats").is_none());
    }

    #[test]
    fn project_set_takes_only_its_fields() {
        assert!(serde_json::from_value::<ProjectSet>(json!({"id": "chats", "color": 3})).is_ok());
        assert!(
            serde_json::from_value::<ProjectSet>(json!({"id": "chats", "folder": "/x"})).is_err()
        );
    }
}
