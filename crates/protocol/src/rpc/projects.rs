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
    /// A placement rule denies the harness on that place.
    pub const HARNESS_DENIED: &str = "harness_denied";
    /// A placement rule denies the login named on that place.
    pub const LOGIN_DENIED: &str = "login_denied";
    /// The coordinator does not serve the login named now.
    pub const LOGIN_UNAVAILABLE: &str = "login_unavailable";
    /// Auto picked this computer, and the harness is missing or signed out there.
    pub const HARNESS_NOT_READY: &str = "harness_not_ready";
    /// A sandbox's agents take the logins its Sharing grants, not the one named.
    pub const LOGIN_SANDBOX: &str = "login_sandbox";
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
    /// The owner set `default_place`, so the apps start there, not on `auto`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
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

pub use vendetta_app_wire::{AUTO, PlaceKind};
use vendetta_app_wire::{ProjectPlace, ProjectRefusal};

/// A place a project's agent could start on, as `list_projects` offers it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PlaceChoice {
    pub place: String,
    #[serde(default)]
    pub kind: PlaceKind,
    /// The worker a sandbox is on, or that makes a run, by name; empty for
    /// this worker's own.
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

impl PlaceChoice {
    /// It as the apps and their kit read it: a refusal split into its code
    /// and the words for people.
    pub fn wire(self) -> ProjectPlace {
        let (refused, reason) = match self.reason.as_deref() {
            Some(reason) => {
                let (code, words) = reason.split_once(':').unwrap_or((reason, ""));
                let refused =
                    serde_json::from_value::<ProjectRefusal>(serde_json::json!(code.trim())).ok();
                let words = if refused.is_some() {
                    words.trim()
                } else {
                    reason.trim()
                };
                let words = if words.is_empty() {
                    refused.map(refusal_words).unwrap_or_default()
                } else {
                    words
                };
                (
                    refused,
                    Some(words.to_owned()).filter(|words| !words.is_empty()),
                )
            }
            None => (None, None),
        };
        ProjectPlace {
            kind: Some(self.kind),
            on: Some(self.on).filter(|on| !on.is_empty()),
            place: self.place,
            os: self.os,
            tags: self.tags,
            checkout: self.checkout,
            clonable: self.clonable,
            refused,
            reason,
        }
    }
}

/// A refusal in the owner's words, for a worker that gave only its code.
fn refusal_words(refusal: ProjectRefusal) -> &'static str {
    match refusal {
        ProjectRefusal::ProjectUnknown => "This project is no longer known.",
        ProjectRefusal::PlaceUnknown => "This place is no longer known.",
        ProjectRefusal::ProjectNoCheckout => {
            "It has no checkout there, and its repository cannot be cloned there."
        }
        ProjectRefusal::ProjectUnreachable => "Its repository does not answer from there.",
        ProjectRefusal::WorkerUnreachable => "That host does not answer now.",
    }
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
    /// A launch may name the place `auto`: there is more than one computer to pick from.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
    /// `auto` is this computer now: the coordinator is away, or too old to pick.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_here: bool,
}

impl ListedProject {
    /// The place `auto`, where a launch may name it.
    pub fn auto_place(&self) -> Option<ProjectPlace> {
        self.auto.then(|| ProjectPlace::auto(self.auto_here))
    }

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
    /// The kinds of run the `run` places among them are of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<vendetta_app_wire::RunKind>,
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

/// The longest a launch waits for the place it asked for: the longest a
/// worker's job making one may run (a new sandbox project's image, clone, and
/// container: 30 minutes), and a little more.
pub const PLACE_WAIT: std::time::Duration = std::time::Duration::from_secs(1830);

/// `create_agent` with `arguments`, through `call`: a launch on a place not
/// made yet answers the job making it, a clone of the project (`clone`) or a
/// run; once that job is done, the same launch is asked again and starts
/// there, a run's on the `place` answered. A failed job is the launch's error.
/// Each step polls every `poll`, for at most [`PLACE_WAIT`], and tells `step`
/// the job as listed.
pub fn create_after_job(
    mut call: impl FnMut(&str, serde_json::Value) -> anyhow::Result<serde_json::Value>,
    mut arguments: serde_json::Value,
    poll: std::time::Duration,
    mut step: impl FnMut(&serde_json::Value),
) -> anyhow::Result<serde_json::Value> {
    use anyhow::Context as _;
    let answer = call("create_agent", arguments.clone())?;
    let Some(id) = answer["job"]["id"].as_str().map(str::to_owned) else {
        return Ok(answer);
    };
    // Where it is made, as the worker placed it: the project's default place
    // when the launch named none.
    let place = answer["place"]
        .as_str()
        .or_else(|| arguments["place"].as_str())
        .unwrap_or(HOST)
        .to_owned();
    let run = !answer["clone"].is_object();
    // This worker's job, else, for another worker's place (`WORKER` or
    // `WORKER/PLACE`), that worker's. A run is a worker itself: its maker is
    // the one the launch named.
    let maker = if run {
        let asked = arguments["place"].as_str().unwrap_or_default();
        asked.split_once('/').map(|(worker, _)| worker.to_owned())
    } else {
        let worker = place.split('/').next().filter(|worker| *worker != HOST);
        worker.map(str::to_owned)
    };
    let (making, made) = if run {
        ("Starting", "start")
    } else {
        ("Cloning it on", "clone")
    };
    let deadline = std::time::Instant::now() + PLACE_WAIT;
    loop {
        let job = match job_of(&mut call, &id, None)? {
            Some(job) => Some(job),
            None => match maker.as_deref() {
                Some(at) => job_of(&mut call, &id, Some(at))
                    .with_context(|| format!("Following the {made} of {place}"))?,
                None => None,
            },
        };
        if let Some(job) = &job {
            step(job);
        }
        match job.as_ref().and_then(|job| job["state"].as_str()) {
            Some("done") => {
                // One Auto picked is asked for by its name, never picked again, and named
                // in the answer as when nothing had to be made.
                let picked = arguments["place"] == AUTO;
                if run || picked {
                    arguments["place"] = serde_json::json!(place);
                }
                let mut answer = call("create_agent", arguments)?;
                if picked && answer.is_object() && answer["place"].is_null() {
                    answer["place"] = serde_json::json!(place);
                }
                return Ok(answer);
            }
            Some("failed") => anyhow::bail!(
                "{making} {place} failed: {}",
                job.as_ref()
                    .and_then(|job| job["error"].as_str())
                    .unwrap_or("no reason given")
            ),
            Some(_) => {}
            None => anyhow::bail!("{making} {place}: its job {id} is gone"),
        }
        anyhow::ensure!(
            std::time::Instant::now() < deadline,
            "{making} {place} took longer than {} s",
            PLACE_WAIT.as_secs()
        );
        std::thread::sleep(poll);
    }
}

/// Job `id` as `jobs` lists it, on this worker or worker `at`.
fn job_of(
    call: &mut impl FnMut(&str, serde_json::Value) -> anyhow::Result<serde_json::Value>,
    id: &str,
    at: Option<&str>,
) -> anyhow::Result<Option<serde_json::Value>> {
    let jobs = call("jobs", serde_json::json!({"at": at}))?;
    Ok(jobs["jobs"]
        .as_array()
        .and_then(|jobs| jobs.iter().find(|job| job["id"] == id))
        .cloned())
}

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

    /// `create_after_job` against a worker whose clone job, on `place`,
    /// reads `states` in turn, then is gone; the launch names `asked`, and
    /// another worker's jobs are refused when `refused`. The calls it made,
    /// in order.
    fn launched(
        states: &[&str],
        place: &str,
        asked: Option<&str>,
        refused: bool,
    ) -> (anyhow::Result<serde_json::Value>, Vec<String>) {
        let mut calls = Vec::new();
        let mut states = states.iter();
        let mut cloned = false;
        let result = create_after_job(
            |method, args| {
                calls.push(format!("{method} {}", args["at"].as_str().unwrap_or("")));
                Ok(match method {
                    "create_agent" if cloned => json!({"target": "$1:@2.%3"}),
                    "create_agent" => {
                        cloned = true;
                        json!({"job": {"id": "j1", "state": "running"}, "place": place,
                            "clone": {"into": "/c"}})
                    }
                    "jobs" if refused && !args["at"].is_null() => {
                        anyhow::bail!("owner_only: jobs is only for the owner")
                    }
                    // Another worker's job is listed there only.
                    _ if place != HOST && args["at"].is_null() => json!({"jobs": []}),
                    _ => match states.next() {
                        Some(state) => {
                            json!({"jobs": [{"id": "j1", "state": state, "error": "no space"}]})
                        }
                        None => json!({"jobs": []}),
                    },
                })
            },
            json!({"project_id": "git:x", "place": asked}),
            std::time::Duration::ZERO,
            |_| {},
        );
        (result, calls)
    }

    #[test]
    fn a_launch_that_clones_first_starts_once_the_clone_is_done() {
        let (started, calls) = launched(&["running", "done"], HOST, Some(HOST), false);
        assert_eq!(started.unwrap()["target"], "$1:@2.%3");
        assert_eq!(calls, ["create_agent ", "jobs ", "jobs ", "create_agent "]);
        // On another worker, its jobs are asked there: the place the worker
        // answers, the project's default one when the launch named none.
        for asked in [Some("mac"), None] {
            let (started, calls) = launched(&["done"], "mac", asked, false);
            assert_eq!(started.unwrap()["target"], "$1:@2.%3");
            assert_eq!(
                calls,
                ["create_agent ", "jobs ", "jobs mac", "create_agent "]
            );
        }
        let (failed, calls) = launched(&["failed"], HOST, None, false);
        assert!(format!("{:#}", failed.unwrap_err()).contains("no space"));
        assert_eq!(calls.last().unwrap(), "jobs ");
        assert!(launched(&[], HOST, None, false).0.is_err());
        // Another worker's refusal is said, never taken for a job gone.
        let refused = launched(&["done"], "mac", Some("mac"), true).0.unwrap_err();
        assert!(format!("{refused:#}").contains("owner_only"), "{refused:#}");
    }

    /// A run is asked for by its kind once: the launch after names the run
    /// made, and its job is its maker's.
    #[test]
    fn a_launch_that_makes_a_run_starts_on_that_run() {
        for (asked, maker) in [("svc", None), ("mac/svc", Some("mac"))] {
            let (mut created, mut steps) = (Vec::new(), Vec::new());
            let started = create_after_job(
                |method, args| {
                    if method == "create_agent" {
                        created.push(args["place"].as_str().unwrap().to_owned());
                        return Ok(match created.len() {
                            1 => json!({"job": {"id": "j1"}, "place": "svc-shop"}),
                            _ => json!({"target": "$1:@2.%3"}),
                        });
                    }
                    let jobs = json!([{"id": "j1", "state": "done", "step": "linked"}]);
                    let here = args["at"].as_str() == maker;
                    Ok(json!({"jobs": if here { jobs } else { json!([]) }}))
                },
                json!({"project_id": "git:x", "place": asked}),
                std::time::Duration::ZERO,
                |job| steps.push(job["step"].as_str().unwrap().to_owned()),
            );
            assert_eq!(started.unwrap()["target"], "$1:@2.%3");
            assert_eq!(created, [asked, "svc-shop"]);
            assert_eq!(steps, ["linked"]);
        }
    }
}
