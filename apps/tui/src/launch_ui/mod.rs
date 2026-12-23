//! The chooser's new-agent dialog: provider, model, effort, and team members.

use crate::terminal::Terminals;
use crate::{
    dialog,
    keys::{Action, Keys},
    terminal::LaunchReceipt,
};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{prelude::*, widgets::Paragraph};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak, mpsc};
use vendetta_app_wire::{LaunchModel, PlaceKind, ProjectPlace};
use vendetta_kit::agent_toasts::refused;
use vendetta_kit::launch::{self, KitLaunchPick, LaunchProject};
use vendetta_kit::new_agent::{KitNewAgent, NewAgentAsk, cannot_start, cannot_use};
use vendetta_protocol::Profile;
use vendetta_protocol::rpc::projects::{HOST, ListedProject};

/// Said when what was reviewed is no longer what would start.
const CHANGED: &str = "What this starts has changed: review it again";
/// How often a launch that clones first asks whether the clone is done.
const CLONE_POLL: std::time::Duration = std::time::Duration::from_secs(1);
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

/// What a dispatched launch returned: where it started, and what went wrong
/// after it started, such as a manager that did not take its brief.
pub(crate) struct Launched {
    receipt: Option<LaunchReceipt>,
    warning: Option<String>,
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
            receipt: None,
            warning,
        });
    }
    // In another person's sandbox: nothing here opens it; it is listed once it starts.
    if value["shared"].is_object() {
        return Ok(Launched {
            receipt: None,
            warning: Some(
                "It started in its sharer's sandbox; it is listed here once it runs, and the apps open its chat."
                    .into(),
            ),
        });
    }
    if value["sandbox"].is_object() {
        let key = value["process_key"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Launch receipt has no process_key"))?;
        // It started; only opening it failed, which is said, never a reason to launch again.
        return Ok(match open_sandbox(key) {
            Ok(opened) => Launched {
                receipt: Some(LaunchReceipt {
                    target: opened.target,
                    server_key: opened.server,
                    launch_token: None,
                }),
                warning,
            },
            Err(error) => Launched {
                receipt: None,
                warning: Some(format!(
                    "It started in its sandbox, which could not be opened: {}",
                    crate::sandboxes_ui::refusal(&format!("{error:#}"))
                )),
            },
        });
    }
    let field = |name: &str, missing: &str| {
        value[name]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| anyhow::anyhow!("{missing}"))
    };
    Ok(Launched {
        receipt: Some(LaunchReceipt {
            target: field("target", "Launch receipt has no exact target")?,
            server_key: field("server_key", "Launch receipt has no physical server")?,
            launch_token: value["launch_token"].as_str().map(str::to_owned),
        }),
        warning,
    })
}

/// The dialog's fields, in order; which are shown depends on the launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    Type,
    Provider,
    Project,
    Place,
    Folder,
    Profile,
    Model,
    Effort,
    TeamModel,
    TeamEffort,
    /// The login it runs on.
    Login,
    Request,
}

/// The suggested one of `models` after `current`, or before it; the
/// provider's default, empty, is first. A typed model leaves the list where
/// it starts.
fn cycled_model(models: &[LaunchModel], current: &str, backwards: bool) -> String {
    let mut choices = vec![""];
    choices.extend(models.iter().map(|model| model.id.as_str()));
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

/// A provider's effort, 1-based; 0 is its default.
fn effort_name(provider: &str, effort: usize) -> Option<String> {
    effort
        .checked_sub(1)
        .and_then(|index| crate::harnesses::efforts(provider).into_iter().nth(index))
}

/// `effort`'s place among `provider`'s efforts, 1-based; 0 when it has none
/// such.
fn effort_index(provider: &str, effort: Option<&str>) -> usize {
    effort
        .and_then(|effort| {
            crate::harnesses::efforts(provider)
                .iter()
                .position(|known| known == effort)
        })
        .map_or(0, |index| index + 1)
}

/// A typed model, refused as the kit refuses it.
fn checked_model(model: &str) -> anyhow::Result<Option<&str>> {
    if let Some(problem) = launch::model_problem(model) {
        anyhow::bail!(problem);
    }
    Ok(Some(model.trim()).filter(|model| !model.is_empty()))
}

/// "Default", naming the workflows' team setting when there is one.
fn team_default(fallback: Option<&str>) -> String {
    fallback.map_or_else(
        || "Default".to_owned(),
        |value| format!("Default ({value})"),
    )
}

/// An empty model field's text: its default, and when focused that one may
/// be typed.
fn default_model(fallback: Option<&str>, focused: bool) -> String {
    let default = team_default(fallback);
    if focused {
        format!("{default} · or type one")
    } else {
        default
    }
}

pub struct Dialog {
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
    /// The model, typed or picked from the provider's suggestions; empty is
    /// the provider's default.
    model: String,
    /// The provider's effort, 1-based; 0 is its default.
    effort: usize,
    /// A new manager's team model for the provider; empty leaves it to
    /// the workflows' team setting.
    team_model: String,
    /// A new manager's team effort, 1-based; 0 leaves it to the workflows.
    team_effort: usize,
    /// The login picked; `None` is the default on the place.
    login: Option<crate::launch_options::Pick>,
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
    /// The launch waits for the clone it asked for: Esc closes the dialog
    /// and both go on.
    cloning: Arc<AtomicBool>,
    /// Held while the dialog is open: a launch that ends after it closed
    /// opens nothing.
    open: Arc<()>,
    error: String,
    /// What went wrong after the launch, which still happened.
    warning: String,
    /// Start in another person's shared project, as a collaborator.
    shared: Option<SharedProject>,
    /// The project records, as `list_projects` lists them.
    projects: Vec<ListedProject>,
    /// Untouched by the owner: the provider follows the default as the
    /// worker's harnesses come up.
    provisional: bool,
    /// The place picked; `None` is the project's `default_place`.
    place: Option<PickedPlace>,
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
}

/// What a place offers a launch, in words: its name, its os and tags, then its
/// checkout or a clone, unless it starts `by_folder`. One it cannot start on
/// says only that: the status line says why, whole. `on` is the computer a
/// sandbox is on, none for this one.
fn place_words(place: &ProjectPlace, on: Option<&str>, by_folder: bool) -> Vec<String> {
    let on = on.unwrap_or("this host");
    let sandbox = place.kind == Some(PlaceKind::Sandbox);
    let mut words = vec![match (sandbox, &place.checkout) {
        (false, _) => place.place.clone(),
        (true, None) => format!("new sandbox on {on}"),
        (true, Some(_)) => format!("sandbox {} on {on}", place.place),
    }];
    if !launch::starts(place, false) {
        words.push("can't start".into());
        return words;
    }
    // One to be made, where it could be on several computers, says what happens
    // first: all are on Linux.
    let hosts = place.host.is_some() || place.beside_hosts == Some(true);
    let made_first = sandbox && hosts && place.checkout.is_none();
    if !made_first && !place.os.is_empty() {
        words.push(vendetta_kit::names::os_name(&place.os));
    }
    if !place.tags.is_empty() {
        words.push(place.tags.join(", "));
    }
    if !by_folder {
        words.extend(match &place.checkout {
            // Its names want the room, and Folder has the path.
            Some(_) if place.host.is_some() => None,
            Some(path) => Some(path.clone()),
            None if made_first => Some("made first, with its own clone".into()),
            None => Some("clones it there".into()),
        });
    }
    words
}

/// `place`'s `words` on a line of `room` columns. The names of one on a host
/// are cut as every client cuts them, and beside one that is made stands only
/// what fits whole.
fn place_line(place: &ProjectPlace, mut words: Vec<String>, room: usize) -> String {
    let view = launch::place_view(place, "", false);
    let lead = if view.new_sandbox { "" } else { "sandbox " };
    let refused = words.get(1).filter(|_| !view.starts);
    let beside = |word: &String| dialog::width(word) + 3;
    if view.sandbox_host.is_some() {
        let names = vendetta_kit::place::short(
            view.host.filter(|_| !view.new_sandbox),
            view.sandbox_name,
            view.sandbox_host,
            room.saturating_sub(lead.len() + refused.map_or(0, beside)),
        );
        words[0] = format!("{lead}{}", names.unwrap_or_default());
        if !view.new_sandbox {
            let mut used = dialog::width(&words[0]);
            let fits = |word: &&String| {
                used += beside(word);
                used <= room
            };
            let whole = words[1..].iter().take_while(fits).count();
            words.truncate(1 + whole);
        }
    }
    words.join(" · ")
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
