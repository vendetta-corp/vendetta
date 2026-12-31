//! The chooser's new-agent dialog: provider, model, effort, and team members.

use crate::terminal::Terminals;
use crate::{
    dialog,
    keys::{Action, Keys},
};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{prelude::*, widgets::Paragraph};
use std::sync::{Arc, Mutex, Weak, mpsc};
use vendetta_app_wire::{AUTO, LaunchModel, PlaceKind, ProjectPlace, RunKind, Start, StartPhase};
use vendetta_kit::agent_toasts::refused;
use vendetta_kit::launch::{self, KitLaunchPick, LaunchProject, PlaceView, RunWords};
use vendetta_kit::new_agent::{KitNewAgent, NewAgentAsk, cannot_start, cannot_use};
use vendetta_kit::start_defaults::KitLaunchOffer;
use vendetta_protocol::Profile;
use vendetta_protocol::rpc::projects::{HOST, ListedProject};

/// Said when what was reviewed is no longer what would start.
const CHANGED: &str = "What this starts has changed: review it again";
/// How often a launch whose place is made first asks how far that is.
const PLACE_POLL: std::time::Duration = std::time::Duration::from_secs(1);
/// The longest request a new manager's brief carries, as the worker allows.
const MAX_TASK: usize = 32 * 1024;
/// The members a dialog lists by name before counting the rest.
const LISTED_MEMBERS: usize = 5;

/// A tagged agent a new manager manages: its conversation, and how the
/// dialog names it.
#[derive(Clone, Debug)]
pub struct Member {
    pub key: String,
    pub name: String,
}

/// Where a finished launch landed: a tmux pane, or a headless process by its
/// `process_key`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchedTarget {
    Pane(crate::terminal::TerminalRef),
    Process(String),
}

/// What a dispatched launch returned: where it started, and what went wrong
/// after it started, such as a manager that did not take its brief.
pub(crate) struct Launched {
    target: Option<LaunchedTarget>,
    warning: Option<String>,
    /// The other computer it started on, by name: no pane of its is here.
    on: Option<String>,
}

/// Where a `create_agent` receipt says the agent started. A sandbox agent's
/// `server_key`, `target`, and `pane` are the sandbox's own, never a place
/// here: it opens through `open_sandbox`, the worker's `focus_sandbox_agent`.
fn launched(
    value: &serde_json::Value,
    open_sandbox: impl FnOnce(&str) -> anyhow::Result<crate::terminal::TerminalRef>,
) -> anyhow::Result<Launched> {
    let warning = (value["briefed"] == false)
        .then(|| {
            let reason = value["brief_error"].as_str().unwrap_or("no reason given").trim_end_matches('.');
            format!(
                "The manager started, but it did not take its brief: {reason}. Tell it what to do from its terminal or chat; nothing was retried."
            )
        })
        .or_else(|| {
            (value["prompted"] == false).then(|| {
                let reason = value["prompt_error"].as_str().unwrap_or("no reason given").trim_end_matches('.');
                format!(
                    "The agent started, but your first message was not sent: {reason}. Send it from its terminal or chat; nothing was retried."
                )
            })
        });
    if value["placement"] == "terminal" {
        return Ok(Launched {
            target: None,
            warning,
            on: None,
        });
    }
    // In another person's sandbox: nothing here opens it; it is listed once it starts.
    if value["shared"].is_object() {
        return Ok(Launched {
            target: None,
            warning: Some(
                "It started in its sharer's sandbox; it is listed here once it runs, and the apps open its chat."
                    .into(),
            ),
            on: None,
        });
    }
    if value["sandbox"].is_object() {
        let key = value["process_key"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Launch receipt has no process_key"))?;
        // It started; only opening it failed, which is said, never a reason to launch again.
        return Ok(match open_sandbox(key) {
            Ok(opened) => Launched {
                target: Some(LaunchedTarget::Pane(opened)),
                warning,
                on: None,
            },
            Err(error) => Launched {
                target: None,
                warning: Some(format!(
                    "It started in its sandbox, which could not be opened: {}",
                    crate::sandboxes_ui::refusal(&format!("{error:#}"))
                )),
                on: None,
            },
        });
    }
    let key = value["process_key"].as_str().unwrap_or_default();
    if vendetta_protocol::worker_identity(key).is_some() {
        let place = value["place"].as_str().unwrap_or("another computer");
        return Ok(Launched {
            target: None,
            warning,
            on: Some(place.split('/').next().unwrap_or(place).to_owned()),
        });
    }
    let target = value["target"].as_str().unwrap_or_default();
    if target.is_empty() || value["placement"] == "headless" || value["headless"] == true {
        anyhow::ensure!(!key.is_empty(), "Launch receipt has no process_key");
        return Ok(Launched {
            target: Some(LaunchedTarget::Process(key.to_owned())),
            warning,
            on: None,
        });
    }
    let server_key = value["server_key"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("Launch receipt has no physical server"))?;
    Ok(Launched {
        target: Some(LaunchedTarget::Pane(crate::terminal::TerminalRef::new(
            server_key,
            target.to_owned(),
        ))),
        warning,
        on: None,
    })
}

/// The dialog's fields, in order; which are shown depends on the launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Type,
    Provider,
    Project,
    Place,
    /// The name of the new run the place makes.
    RunName,
    Folder,
    Profile,
    Model,
    Effort,
    TeamModel,
    TeamEffort,
    /// The login it runs on.
    Login,
    /// Regular (in a terminal) or Headless (without one).
    Headless,
    Request,
}

/// The one of `ids` after `current`, or before it. Empty picks none, which
/// starts `default`: it stands where that one is listed, else first. A typed
/// one leaves the list where it starts.
fn cycled_pick<'a>(
    ids: impl IntoIterator<Item = &'a String>,
    default: Option<&str>,
    current: &str,
    backwards: bool,
) -> String {
    let unpicked = |id: &'a str| if Some(id) == default { "" } else { id };
    let mut choices: Vec<&str> = ids.into_iter().map(|id| unpicked(id)).collect();
    if !choices.contains(&"") {
        choices.insert(0, "");
    }
    let current = if Some(current) == default {
        ""
    } else {
        current
    };
    let count = choices.len();
    let next = match choices.iter().position(|choice| *choice == current) {
        Some(index) => cycled(index, count, backwards),
        None if backwards => count - 1,
        None => 0,
    };
    choices[next].to_owned()
}

/// The next of `count` choices after `index`, or before it, wrapping.
fn cycled(index: usize, count: usize, backwards: bool) -> usize {
    (index + if backwards { count - 1 } else { 1 }) % count
}

/// The one of `providers` after `current`, or before it; the first when
/// `current` is not one.
fn cycled_provider(providers: Vec<String>, current: &str, backwards: bool) -> String {
    let next = match providers.iter().position(|provider| provider == current) {
        Some(index) => cycled(index, providers.len(), backwards),
        None => 0,
    };
    providers
        .into_iter()
        .nth(next)
        .unwrap_or_else(|| current.to_owned())
}

/// The models' ids.
fn ids(models: &[LaunchModel]) -> impl Iterator<Item = &String> {
    models.iter().map(|model| &model.id)
}

/// A typed model, refused as the kit refuses it.
fn checked_model(model: &str) -> anyhow::Result<Option<&str>> {
    if let Some(problem) = launch::model_problem(model) {
        anyhow::bail!(problem);
    }
    Ok(Some(model.trim()).filter(|model| !model.is_empty()))
}

/// What a team's agents run with where its manager chose nothing: "Default",
/// naming what that is where it is known.
fn team_default(id: Option<&String>, label: &str) -> String {
    id.map_or_else(|| "Default".to_owned(), |_| format!("Default ({label})"))
}

/// An empty model field's text: what it starts with, and when focused that
/// one may be typed.
fn or_type(label: String, focused: bool) -> String {
    if focused {
        format!("{label} · or type one")
    } else {
        label
    }
}

pub struct Dialog {
    /// Opened from the Chats view: the chat of what it starts opens once listed.
    pub(crate) opens_chat: bool,
    /// A group chat can be made in its place: the Chats view makes it.
    pub(crate) offers_group: bool,
    /// That is what the owner chose.
    pub(crate) group: bool,
    /// The provider's id; empty while the worker lists none to launch.
    provider: String,
    /// The provider the owner picked, which a sandbox may not run: outside
    /// it, that one is back.
    picked: String,
    /// The default the dialog last started on.
    seeded: String,
    project: String,
    cwd: String,
    profiles: Vec<Profile>,
    profile: usize,
    /// The model, typed or picked from the provider's suggestions; empty
    /// leaves it to the provider.
    model: String,
    /// The effort; empty leaves it to the provider.
    effort: String,
    /// A new manager's team model for the provider; empty leaves it to
    /// the workflows' team setting.
    team_model: String,
    /// A new manager's team effort; empty leaves it to the workflows.
    team_effort: String,
    /// The login picked; `None` is the default on the place.
    login: Option<crate::launch_options::Pick>,
    /// The owner's choice of headless (`Some(true)` = Headless, `Some(false)` = Regular);
    /// `None` takes the computer's default.
    headless: Option<bool>,
    field: usize,
    /// What the review shown starts, as `create_agent` takes it.
    reviewed: Option<serde_json::Value>,
    dispatched: bool,
    /// Start in a new `[launch] window` window instead of tmux.
    window: bool,
    /// The terminal to start in, when not `[launch] terminal`.
    terminal: Option<String>,
    /// Start a manager, which gets a brief, instead of an ordinary agent.
    manager: bool,
    /// The host tmux server the chooser shows, where a sandbox agent's attach pane opens.
    server: String,
    /// The tagged agents the new manager manages; with any, it is a manager.
    members: Vec<Member>,
    /// The owner's request, which the new manager's brief carries, or an
    /// agent's first message when a page gave it a draft.
    task: String,
    /// A page's draft opened it: an agent's first message is asked too.
    first: bool,
    receiver: Option<mpsc::Receiver<Result<Launched, String>>>,
    /// The launch under way. While its place is made, Esc closes the dialog
    /// and both go on.
    making: Arc<Mutex<Making>>,
    /// Held while the dialog is open: a launch that ends after it closed
    /// opens nothing.
    open: Arc<()>,
    error: String,
    /// What went wrong after the launch, which still happened.
    warning: String,
    started_on: Option<String>,
    /// Start in another person's shared project, as a collaborator.
    shared: Option<SharedProject>,
    /// The project records, as `list_projects` lists them.
    projects: Vec<ListedProject>,
    /// The kinds of run their places make.
    runs: Vec<RunWords>,
    /// The workers that are runs, by name.
    run_workers: Vec<String>,
    /// Untouched by the owner: the provider follows the default as the
    /// worker's harnesses come up.
    provisional: bool,
    /// The place picked; `None` is the project's `default_place`.
    place: Option<PickedPlace>,
    /// The name typed for a new run, kept while other places are looked at.
    run_name: String,
    /// The record it starts in, as last listed, once it no longer is.
    gone: Option<ListedProject>,
    /// The sandbox it starts in is no longer listed.
    sandbox_gone: bool,
    /// The owner typed in the Folder: it stays theirs on any place.
    folder_edited: bool,
    /// The sandbox projects, as `list_sandboxes` lists them: one no record
    /// lists starts in its sandbox by name.
    sandboxes: Vec<crate::sandboxes_ui::Project>,
    /// The place, whether it is a sandbox, and the reads of the options and
    /// harnesses, the picks were last settled on.
    settled: Option<(String, bool, u64, u64)>,
}

/// A place the owner picked: it belongs to its project, and is kept as last
/// listed, which words it once it is gone.
struct PickedPlace {
    /// Its record's id.
    project: String,
    seen: ProjectPlace,
    /// The kinds of run then, which word a run once it is gone.
    runs: Vec<RunWords>,
}

/// What a place offers a launch, as the kit's pickers say it: its name, then
/// its system and tags, then what a start there does, unless it starts by
/// folder or that is `said` beneath the fields, as why it cannot start is.
fn place_words(place: &PlaceView, said: bool) -> String {
    let status = (place.starts && !said).then_some(place.status.as_str());
    [Some(place.name.as_str()), Some(&place.detail), status]
        .into_iter()
        .flatten()
        .filter(|words| !words.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// A listed project as the kit reads one, its new runs of the kinds `runs`.
pub(crate) fn launch_project(listed: &ListedProject, runs: Vec<RunWords>) -> LaunchProject {
    let project = LaunchProject {
        name: listed.record.name.clone(),
        record: Some(listed.record.id.clone()),
        default_place: listed.record.default_place.clone(),
        places: listed.places.iter().cloned().map(|p| p.wire()).collect(),
        chats: listed.record.chats,
        runs,
        ..LaunchProject::default()
    };
    match listed.auto_place() {
        Some(auto) => project.with_auto(auto, listed.record.pinned),
        None => project,
    }
}

/// `project` with the host each of this worker's `sandboxes` is on, which its
/// places leave out and the kit words.
pub(crate) fn on_hosts(
    mut project: LaunchProject,
    sandboxes: &[crate::sandboxes_ui::Project],
) -> LaunchProject {
    let places = project.places.iter_mut();
    for place in places.filter(|place| place.kind == Some(PlaceKind::Sandbox)) {
        if place.on.is_none() {
            place.on = own_sandbox(sandboxes, &place.place).and_then(|own| own.on_host.clone());
        }
    }
    project
}

/// This worker's sandbox `name`.
fn own_sandbox<'a>(
    sandboxes: &'a [crate::sandboxes_ui::Project],
    name: &str,
) -> Option<&'a crate::sandboxes_ui::Project> {
    sandboxes
        .iter()
        .find(|sandbox| sandbox.worker.is_none() && sandbox.name == name)
}

/// The kinds of run as the kit words them.
pub(crate) fn run_words(runs: &[RunKind]) -> Vec<RunWords> {
    runs.iter()
        .map(|run| RunWords {
            kind: run.kind.clone(),
            name: run.name.clone(),
        })
        .collect()
}

/// A launch under way, as its thread follows it.
#[derive(Default)]
struct Making {
    /// Its start once its place is made first, which the kit words.
    start: Option<Start>,
    /// What to ask for again once it failed; none when it may have started.
    again: Option<serde_json::Value>,
}

impl Making {
    /// Takes `create_agent`'s answer to `asked`. Only a refusal by its code
    /// surely started nothing, and a job making its place: a run's then has
    /// its name, by which asking again joins the same one.
    fn answered(
        &mut self,
        mut asked: serde_json::Value,
        answer: &anyhow::Result<serde_json::Value>,
        manager: bool,
    ) {
        let answer = match answer {
            Ok(answer) if answer["job"].is_object() => answer,
            Ok(_) => return,
            Err(error) => {
                self.again = refused(&error.to_string()).map(|_| asked);
                return;
            }
        };
        let place = answer["place"].as_str().unwrap_or(HOST);
        let run: Option<RunKind> = serde_json::from_value(answer["run"].clone()).ok();
        if run.is_some() {
            // Another worker's run is asked for through its maker.
            let maker = asked["place"].as_str().and_then(|at| at.split_once('/'));
            asked["place"] = match maker {
                Some((maker, _)) => format!("{maker}/{place}").into(),
                None => place.into(),
            };
        }
        self.again = Some(asked);
        let mut start = Start {
            phase: StartPhase::Launching,
            reason: None,
            since_ms: vendetta_protocol::now_ms_i64(),
            step: None,
            steps: Vec::new(),
            place: (place != HOST).then(|| place.to_owned()),
            run,
            retry: false,
            manager,
        };
        at_step(&mut start, &answer["job"]);
        self.start = Some(start);
    }
}

/// The step `job` is on, of its steps.
fn at_step(start: &mut Start, job: &serde_json::Value) {
    start.step = job["step"].as_str().map(str::to_owned);
    start.steps = serde_json::from_value(job["steps"].clone()).unwrap_or_default();
}

/// Another person's project this person may start agents in.
pub struct SharedProject {
    /// Their person name.
    pub person: String,
    /// The project as they name it.
    pub project: String,
    /// Their display name.
    pub by: String,
    /// Why nothing starts there now.
    pub gone: Option<ShareGone>,
}

/// Why another person's project starts nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareGone {
    /// Their Vendetta does not answer now.
    Unreachable,
    /// They share it no more.
    Ended,
}

impl ShareGone {
    pub fn of(state: vendetta_protocol::SharedState) -> Option<Self> {
        (state == vendetta_protocol::SharedState::Unreachable).then_some(Self::Unreachable)
    }
}

mod draw;
mod input;
mod place;
mod team;

pub use team::TeamDialog;
#[cfg(test)]
use team::TeamInput;

#[cfg(test)]
mod tests;

/// Whether `folder` is `root` or inside it.
fn inside(folder: &str, root: &str) -> bool {
    let root = root.trim_end_matches('/');
    folder == root
        || folder
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
}
