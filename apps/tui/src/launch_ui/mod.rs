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
use vendetta_protocol::Profile;
use vendetta_protocol::rpc::projects::{HOST, ListedProject, PlaceChoice, refusals};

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
            let reason = value["brief_error"].as_str().unwrap_or("no reason given");
            format!(
                "The manager started, but it did not take its brief: {reason}. Tell it what to do from its terminal or chat; nothing was retried."
            )
        })
        .or_else(|| {
            (value["prompted"] == false).then(|| {
                let reason = value["prompt_error"].as_str().unwrap_or("no reason given");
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

/// A harness placement denies on the place, with its reason.
fn harness_denied_words(harness: &str, reason: &str) -> String {
    format!("{harness} can't start here: {reason}")
}

/// A login placement denies on the place, with its reason.
fn login_denied_words(label: &str, reason: &str) -> String {
    format!("{label} can't be used here: {reason}")
}

/// The codes a start's refusal begins with: the place's and placement's.
const REFUSALS: [&str; 9] = [
    refusals::HARNESS_DENIED,
    refusals::LOGIN_DENIED,
    "login_unavailable",
    "login_sandbox",
    refusals::UNKNOWN,
    refusals::NO_CHECKOUT,
    refusals::UNREACHABLE,
    refusals::PLACE_UNKNOWN,
    refusals::WORKER_UNREACHABLE,
];

/// A refused start's message without its code; none for other errors.
fn refused(error: &str) -> Option<&str> {
    REFUSALS.iter().find_map(|code| {
        error
            .strip_prefix(code)?
            .strip_prefix(':')
            .map(str::trim)
            .filter(|said| !said.is_empty())
    })
}

/// The provider's suggested model on `login` after `current`, or before it;
/// the provider's default, empty, is first. A typed model leaves the list
/// where it starts.
fn cycled_model(
    provider: &str,
    login: Option<crate::launch_options::Pick>,
    current: &str,
    backwards: bool,
) -> String {
    let models = crate::launch_options::models_on(provider, login);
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

/// The launchable provider after `current`, or before it, in the worker's
/// order; the first when `current` is not one.
fn cycled_provider(current: &str, backwards: bool) -> String {
    let providers = crate::harnesses::launchable();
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

/// A typed model, refused unless it is one word not starting with -.
fn checked_model(model: &str) -> anyhow::Result<Option<&str>> {
    let model = model.trim();
    if model.is_empty() {
        return Ok(None);
    }
    anyhow::ensure!(
        !model.starts_with('-') && !model.chars().any(char::is_whitespace),
        "A model is one word, not starting with -"
    );
    Ok(Some(model))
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
    confirming: bool,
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
    place: Option<String>,
    /// The owner typed in the Folder: it stays theirs on any place.
    folder_edited: bool,
    /// The sandbox projects, as `list_sandboxes` lists them: a project
    /// named here starts in its sandbox.
    sandboxes: Vec<crate::sandboxes_ui::Project>,
    /// The place and options read the picks were last settled on.
    settled: Option<(String, u64)>,
}

/// A place by name: a host's, or a sandbox and the computer it is on.
fn place_name(choice: &PlaceChoice) -> String {
    let sandbox = choice.kind == vendetta_protocol::rpc::projects::PlaceKind::Sandbox;
    let on = match (&choice.host, choice.on.as_str()) {
        (Some(host), _) => host,
        (None, "") => "this host",
        (None, on) => on,
    };
    match (sandbox, &choice.checkout) {
        (false, _) => choice.place.clone(),
        (true, None) => format!("new sandbox on {on}"),
        (true, Some(_)) => format!("sandbox {} on {on}", choice.place),
    }
}

/// Whether a start there makes the project's sandbox first.
fn makes_sandbox(choice: &PlaceChoice) -> bool {
    choice.kind == vendetta_protocol::rpc::projects::PlaceKind::Sandbox && choice.checkout.is_none()
}

/// What a place offers a launch, in words: its os and tags, then its
/// checkout, a clone, or why it cannot start there.
fn place_words(choice: &PlaceChoice) -> String {
    let mut words = vec![place_name(choice)];
    match choice.os.as_str() {
        "" => {}
        "linux" => words.push("Linux".into()),
        "macos" => words.push("macOS".into()),
        os => words.push(os.to_owned()),
    }
    if !choice.tags.is_empty() {
        words.push(choice.tags.join(", "));
    }
    words.push(match (&choice.reason, &choice.checkout) {
        (Some(reason), _) => format!("cannot start: {}", refusal(reason)),
        (None, Some(path)) => path.clone(),
        (None, None) if choice.clonable => "clones it there".into(),
        (None, None) => "no checkout".into(),
    });
    words.join(" · ")
}

/// A place's refusal in words: the worker's reason after its code, else
/// what the code means.
fn refusal(reason: &str) -> String {
    let (code, said) = reason
        .split_once(':')
        .map_or((reason, ""), |(code, said)| (code.trim(), said.trim()));
    if !said.is_empty() {
        return said.to_owned();
    }
    match code {
        refusals::NO_CHECKOUT => "no checkout there, and it cannot be cloned there".into(),
        refusals::UNREACHABLE => "its remote does not answer from there".into(),
        refusals::PLACE_UNKNOWN => "no such place".into(),
        refusals::UNKNOWN => "the worker has no such project".into(),
        refusals::WORKER_UNREACHABLE => "that host does not answer now".into(),
        _ => reason.to_owned(),
    }
}

/// Another person's project this person may start agents in.
pub struct SharedProject {
    /// Their person name.
    pub person: String,
    /// The project as they name it.
    pub project: String,
    /// Their display name.
    pub by: String,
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
