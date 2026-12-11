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

/// What a place offers a launch, in words: its os and tags, then its
/// checkout, a clone, or why it cannot start there.
fn place_words(choice: &PlaceChoice) -> String {
    let sandbox = choice.kind == vendetta_protocol::rpc::projects::PlaceKind::Sandbox;
    let on = if choice.on.is_empty() {
        "this host"
    } else {
        choice.on.as_str()
    };
    let mut words = vec![match (sandbox, &choice.checkout) {
        (false, _) => choice.place.clone(),
        (true, None) => format!("new sandbox on {on}"),
        (true, Some(_)) => format!("sandbox {} on {on}", choice.place),
    }];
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

impl Dialog {
    pub fn new(project: String, cwd: String, profiles: Vec<Profile>) -> Self {
        Self {
            provider: crate::launch_options::default_provider(),
            project,
            cwd,
            profiles,
            profile: 0,
            model: String::new(),
            effort: 0,
            team_model: String::new(),
            team_effort: 0,
            login: None,
            field: 0,
            confirming: false,
            dispatched: false,
            window: false,
            terminal: None,
            server: String::new(),
            manager: false,
            members: Vec::new(),
            task: String::new(),
            first: false,
            receiver: None,
            cloning: Arc::default(),
            open: Arc::default(),
            error: String::new(),
            warning: String::new(),
            shared: None,
            projects: Vec::new(),
            place: None,
            folder_edited: false,
            provisional: true,
            sandboxes: Vec::new(),
            settled: None,
        }
    }

    /// The sandbox projects, whose agents start in their sandboxes.
    pub fn with_sandboxes(mut self, sandboxes: Vec<crate::sandboxes_ui::Project>) -> Self {
        self.sandboxes = sandboxes;
        self
    }

    /// The sandbox project the launch starts in, if it names one.
    fn sandbox(&self) -> Option<&crate::sandboxes_ui::Project> {
        if self.window || self.shared.is_some() {
            return None;
        }
        let project = self.project.trim();
        self.sandboxes
            .iter()
            .find(|sandbox| sandbox.name == project)
    }

    /// What the review says the launch does, before `confirm` confirms it.
    fn review(&self, provider: &str, confirm: &str) -> String {
        // Where it starts: the place picked, a sandbox project's sandbox
        // (here or on a host, which the project's Agents window shows), or
        // the project's Agents window here.
        let (place, shown) = self.whereabouts();
        let shown = if shown {
            ", shown in the project's Agents window"
        } else {
            ""
        };
        if self.manager {
            let members = match self.members.len() {
                0 => String::new(),
                1 => " of 1 agent".to_owned(),
                count => format!(" of {count} agents"),
            };
            let brief =
                "then sends it its brief: the manager instructions, its team, and your request";
            return match place {
                Some(place) => format!(
                    "Starts {provider} in {place} as a manager{members}{shown}, {brief}. {confirm} confirms."
                ),
                None => format!(
                    "Starts {provider} in the project's Agents window as a manager{members}, {brief}. {confirm} confirms."
                ),
            };
        }
        let first = if self.prompts() && !self.task.trim().is_empty() {
            ", then sends it your first message"
        } else {
            ""
        };
        match place {
            Some(place) => {
                format!("Starts {provider} in {place}{shown}{first}. {confirm} confirms.")
            }
            None => format!(
                "Starts {provider} in {}{first}. {confirm} confirms.",
                if self.window {
                    "a new terminal window"
                } else {
                    "the project's Agents window"
                },
            ),
        }
    }

    /// Where the launch starts other than here, in words, and whether that
    /// is a sandbox the project's Agents window shows.
    fn whereabouts(&self) -> (Option<String>, bool) {
        if self.window {
            return (None, false);
        }
        if let Some((_, choice)) = self.elsewhere() {
            let sandbox = self
                .sandboxes
                .iter()
                .find(|sandbox| sandbox.name == choice.place);
            let at = match sandbox {
                Some(sandbox) => format!("the place {}, {}", choice.place, sandbox.place()),
                None => choice.place.clone(),
            };
            let words = if choice.checkout.is_some() {
                format!("its checkout on {at}")
            } else {
                format!("a new clone on {at}, made first")
            };
            return (Some(words), sandbox.is_some());
        }
        match self.sandbox() {
            Some(sandbox) => (Some(sandbox.place()), true),
            None => (None, false),
        }
    }

    /// Offers the places of the records `list_projects` lists.
    pub fn with_projects(mut self, projects: Vec<ListedProject>) -> Self {
        self.projects = projects;
        self
    }

    /// The record it starts in: the one named as the Project, else the one
    /// whose checkout here holds the folder. Chats has no places to offer.
    fn record(&self) -> Option<&ListedProject> {
        if self.window || self.shared.is_some() {
            return None;
        }
        let name = self.project.trim();
        let folder = self.cwd.trim().trim_end_matches('/');
        self.projects
            .iter()
            .filter(|listed| !listed.record.chats && !listed.places.is_empty())
            .find(|listed| !name.is_empty() && listed.record.name == name)
            .or_else(|| {
                (name.is_empty() && !folder.is_empty()).then_some(())?;
                self.projects.iter().find(|listed| {
                    !listed.record.chats
                        && !listed.places.is_empty()
                        && listed
                            .record
                            .checkouts
                            .iter()
                            .any(|checkout| checkout.own_host() && inside(folder, &checkout.path))
                })
            })
    }

    /// The place it starts on, and what that place offers.
    fn place(&self) -> Option<(&ListedProject, &PlaceChoice)> {
        let record = self.record()?;
        // A place picked for another project gives way to this one's default.
        let find = |place: &str| record.places.iter().find(|choice| choice.place == place);
        let choice = self
            .place
            .as_deref()
            .and_then(find)
            .or_else(|| find(&record.record.default_place))?;
        Some((record, choice))
    }

    /// Whether it starts other than in a folder here: by the project's id, in
    /// its checkout on another place or a clone of it, or in a clone here
    /// when this host has no checkout and the folder, which the owner did not
    /// type, is not here (another worker's checkout).
    fn elsewhere(&self) -> Option<(&ListedProject, &PlaceChoice)> {
        self.place().filter(|(_, choice)| {
            choice.place != HOST
                || (choice.checkout.is_none()
                    && choice.clonable
                    && choice.reason.is_none()
                    && !self.folder_edited
                    && !std::path::Path::new(self.cwd.trim()).is_dir())
        })
    }

    /// The folder within its checkout here, which it starts in there too.
    fn subdir(&self) -> Option<String> {
        let record = self.record()?;
        let folder = self.cwd.trim().trim_end_matches('/');
        record
            .record
            .checkouts
            .iter()
            .filter(|checkout| checkout.own_host())
            .find_map(|checkout| {
                folder
                    .strip_prefix(checkout.path.trim_end_matches('/'))?
                    .strip_prefix('/')
                    .filter(|rest| !rest.is_empty())
                    .map(str::to_owned)
            })
    }

    /// Picks the next place, or the one before.
    fn cycle_place(&mut self, backwards: bool) {
        let Some(record) = self.record() else {
            return;
        };
        let places: Vec<String> = record.places.iter().map(|c| c.place.clone()).collect();
        let current = self.place().map(|(_, choice)| choice.place.clone());
        let index = current
            .and_then(|current| places.iter().position(|place| *place == current))
            .unwrap_or(0);
        let next = cycled(index, places.len(), backwards);
        let default = record.record.default_place.clone();
        self.place = places.get(next).filter(|place| **place != default).cloned();
    }

    /// Here, with a folder the owner did not type outside its checkout here
    /// (a sandbox's pane's, say): that checkout.
    fn here_instead(&self) -> Option<String> {
        if self.folder_edited || self.in_checkout_here() {
            return None;
        }
        self.place()
            .filter(|(_, choice)| choice.place == HOST)
            .and_then(|(_, choice)| choice.checkout.clone())
    }

    /// The checkout here that holds the folder, the innermost of several.
    fn checkout_of_folder(&self) -> Option<&str> {
        let folder = self.cwd.trim().trim_end_matches('/');
        self.record()?
            .record
            .checkouts
            .iter()
            .filter(|checkout| checkout.own_host() && inside(folder, &checkout.path))
            .map(|checkout| checkout.path.trim_end_matches('/'))
            .max_by_key(|path| path.len())
    }

    /// A folder the owner did not type, in another of the project's
    /// checkouts here (a worktree an agent runs in): the checkout a start
    /// here takes, as the worker picks it, at the same folder within it
    /// when it has that folder.
    pub fn at_main_checkout(mut self) -> Self {
        if self.folder_edited {
            return self;
        }
        let Some(record) = self.record() else {
            return self;
        };
        let (Some(main), Some(from)) = (record.checkout_here(), self.checkout_of_folder()) else {
            return self;
        };
        let main = main.trim_end_matches('/');
        if main == from {
            return self;
        }
        let folder = self.cwd.trim().trim_end_matches('/');
        let within = folder[from.len()..].trim_start_matches('/');
        let moved = std::path::Path::new(main).join(within);
        self.cwd = if !within.is_empty() && moved.is_dir() {
            moved.display().to_string()
        } else {
            main.to_owned()
        };
        self
    }

    /// Whether the owner typed a folder in a checkout here other than the
    /// one a launch by the project's id would take: it starts there, by folder.
    fn typed_other_checkout(&self) -> bool {
        self.folder_edited
            && self.checkout_of_folder().is_some_and(|from| {
                self.record()
                    .and_then(|record| record.checkout_here())
                    .is_some_and(|main| main.trim_end_matches('/') != from)
            })
    }

    /// Whether the folder is in the project's checkout here.
    fn in_checkout_here(&self) -> bool {
        let folder = self.cwd.trim().trim_end_matches('/');
        self.record().is_some_and(|record| {
            record
                .record
                .checkouts
                .iter()
                .any(|checkout| checkout.own_host() && inside(folder, &checkout.path))
        })
    }

    /// Whether it starts a chat: in a host, with neither a project nor a
    /// folder, so the worker gives it a new folder in Chats.
    fn chat(&self) -> bool {
        !self.window
            && self.shared.is_none()
            && self.project.trim().is_empty()
            && self.cwd.trim().is_empty()
    }

    /// Start in another person's shared project, in their sandbox: only the
    /// provider, model, and effort are this person's to choose.
    pub fn in_shared(mut self, shared: SharedProject) -> Self {
        self.shared = Some(shared);
        self
    }

    /// Launch in the terminal the chooser opened from.
    pub fn in_terminal(mut self, terminal: String) -> Self {
        self.terminal = Some(terminal);
        self
    }

    /// Open what starts in a sandbox through its attach pane on `server`.
    pub fn on_server(mut self, server: String) -> Self {
        self.server = server;
        self
    }

    /// Launch outside tmux; the project is then the git root of the cwd.
    pub fn in_window(mut self) -> Self {
        self.window = true;
        self
    }

    /// Start a manager of `members`, the tagged agents; the type is fixed.
    pub fn managing(mut self, members: Vec<Member>) -> Self {
        self.manager = true;
        self.members = members;
        self
    }

    /// Whether this launch starts a manager.
    /// Opened with a page's `draft` (`new_agent`): the first message,
    /// focused, starts as it, for the owner to finish. An agent in a
    /// terminal window or a shared project takes no first message here.
    pub fn with_draft(mut self, draft: String) -> Self {
        self.first = true;
        self.task = draft;
        if let Some(index) = self
            .inputs()
            .iter()
            .position(|input| *input == Input::Request)
        {
            self.field = index;
        }
        self
    }

    /// An ordinary agent's launch that sends its first message.
    fn prompts(&self) -> bool {
        self.first && !self.manager && !self.window && self.shared.is_none()
    }

    pub fn manager(&self) -> bool {
        self.manager
    }

    /// Whether the launch happened with a warning the dialog still shows.
    pub fn warned(&self) -> bool {
        !self.warning.is_empty()
    }

    /// Opened before the worker listed its harnesses: follows the default
    /// as they come up, until the owner changes anything.
    pub fn adopt_default_provider(&mut self) {
        if !self.provisional || self.confirming || self.dispatched {
            return;
        }
        let provider = crate::launch_options::default_provider();
        if !provider.is_empty() && provider != self.provider {
            self.seed_provider(&provider);
        }
    }

    pub fn seed_provider(&mut self, provider: &str) {
        self.provider = if crate::harnesses::launchable()
            .iter()
            .any(|id| id == provider)
        {
            provider.to_owned()
        } else {
            cycled_provider(provider, false)
        };
        self.profile = 0;
        self.model.clear();
        self.effort = 0;
        self.team_model.clear();
        self.team_effort = 0;
        self.login = None;
        self.settle_place();
    }

    /// Opened, its project changed, or the options read again: a pick
    /// denied on the place now moves to the allowed default. Stepping onto
    /// a denied pick leaves it, grayed, to refuse at review.
    pub fn settle(&mut self) {
        if self.confirming || self.dispatched {
            return;
        }
        let key = (self.placement_place(), crate::launch_options::generation());
        if self.settled.as_ref() != Some(&key) {
            self.settle_place();
        }
    }

    fn efforts(&self) -> Vec<String> {
        crate::harnesses::efforts(&self.provider)
    }

    /// The place placement reads a start by: the place picked, a sandbox
    /// project's sandbox, else this host.
    fn placement_place(&self) -> String {
        if let Some((_, choice)) = self.place() {
            return choice.place.clone();
        }
        match self.sandbox() {
            Some(sandbox) => sandbox.placement_key(),
            None => HOST.to_owned(),
        }
    }

    /// Why the harness may not start on the place, when placement denies it.
    fn harness_denied(&self) -> Option<String> {
        if self.shared.is_some() || self.provider.is_empty() {
            return None;
        }
        crate::launch_options::denied(&self.placement_place(), &self.provider)
    }

    /// The Login row: the harness's logins on the place. A sandbox's agents
    /// take what its Sharing grants, and a shared project's its sharer's.
    fn login_row(&self) -> crate::launch_options::LoginRow {
        if self.sandbox().is_some() || self.shared.is_some() {
            return Default::default();
        }
        crate::launch_options::login_row(&self.placement_place(), &self.provider)
    }

    /// The login it runs on: as picked, else the place's default.
    fn login(&self) -> Option<crate::launch_options::LoginChoice> {
        let row = self.login_row();
        let pick = self.login.or(row.default)?;
        row.logins.into_iter().find(|login| login.pick == pick)
    }

    /// The login whose models the Model list offers.
    fn model_login(&self) -> Option<crate::launch_options::Pick> {
        self.login().map(|login| login.pick)
    }

    /// Picks the next login on the row, or the one before; denied ones show,
    /// grayed, and refuse the launch.
    fn cycle_login(&mut self, backwards: bool) {
        let row = self.login_row();
        if row.logins.is_empty() {
            return;
        }
        let current = self.login().map(|login| login.pick);
        let index = current
            .and_then(|pick| row.logins.iter().position(|login| login.pick == pick))
            .unwrap_or(0);
        let next = cycled(index, row.logins.len(), backwards);
        self.login = Some(row.logins[next].pick);
        self.keep_models();
    }

    /// A suggested model not on the login now goes back to default.
    fn keep_models(&mut self) {
        let models = crate::launch_options::models(&self.provider);
        let offered = crate::launch_options::models_on(&self.provider, self.model_login());
        for model in [&mut self.model, &mut self.team_model] {
            let suggested = models.iter().any(|known| known.id == *model);
            if suggested && !offered.iter().any(|known| known.id == *model) {
                model.clear();
            }
        }
    }

    /// After the place changed: a harness denied there gives way to the
    /// default, else the first allowed; a login denied there to the default.
    fn settle_place(&mut self) {
        if self.harness_denied().is_some() {
            let place = self.placement_place();
            let allowed =
                |provider: &String| crate::launch_options::denied(&place, provider).is_none();
            let default = crate::launch_options::default_provider();
            let launchable = crate::harnesses::launchable();
            let next = launchable
                .iter()
                .find(|provider| **provider == default && allowed(provider))
                .or_else(|| launchable.iter().find(|provider| allowed(provider)))
                .cloned();
            if let Some(next) = next {
                self.move_to_provider(next);
            }
        }
        if self.login().is_some_and(|login| login.denied.is_some()) {
            self.login = None;
            let row = self.login_row();
            if self.login().is_some_and(|login| login.denied.is_some()) {
                self.login = row
                    .logins
                    .iter()
                    .find(|login| login.denied.is_none())
                    .map(|login| login.pick);
            }
        }
        self.keep_models();
        self.settled = Some((self.placement_place(), crate::launch_options::generation()));
    }

    /// Switches provider, keeping the efforts when the new one has them too.
    /// Models and logins are each provider's own, so they go back to default.
    fn switch_provider(&mut self, backwards: bool) {
        let next = cycled_provider(&self.provider, backwards);
        self.move_to_provider(next);
    }

    fn move_to_provider(&mut self, new: String) {
        let old = std::mem::replace(&mut self.provider, new);
        let new = &self.provider;
        self.profile = 0;
        self.model.clear();
        self.team_model.clear();
        self.login = None;
        self.effort = effort_index(new, effort_name(&old, self.effort).as_deref());
        self.team_effort = effort_index(new, effort_name(&old, self.team_effort).as_deref());
    }

    /// Whether the dialog asks for a new manager's team model and effort.
    fn asks_team(&self) -> bool {
        self.manager && !self.window
    }

    /// The configured session profiles for the provider, when it takes them.
    fn profiles(&self) -> impl Iterator<Item = &Profile> {
        let takes = crate::harnesses::has(
            &self.provider,
            vendetta_protocol::Capability::SessionProfiles,
        );
        self.profiles
            .iter()
            .filter(move |p| takes && p.provider.as_str() == self.provider)
    }

    /// The fields shown: the type only when nothing was tagged, after the
    /// fields an ordinary launch has always had, and the request only for a
    /// manager.
    fn inputs(&self) -> Vec<Input> {
        if self.shared.is_some() {
            let mut inputs = vec![Input::Provider, Input::Project, Input::Model];
            if !self.efforts().is_empty() {
                inputs.push(Input::Effort);
            }
            return inputs;
        }
        let mut inputs = vec![Input::Provider];
        if !self.login_row().logins.is_empty() {
            inputs.push(Input::Login);
        }
        inputs.push(Input::Project);
        if self.record().is_some() {
            inputs.push(Input::Place);
        }
        inputs.extend([Input::Folder, Input::Profile, Input::Model]);
        if !self.efforts().is_empty() {
            inputs.push(Input::Effort);
        }
        if self.members.is_empty() {
            inputs.push(Input::Type);
        }
        if self.asks_team() {
            inputs.push(Input::TeamModel);
            if !self.efforts().is_empty() {
                inputs.push(Input::TeamEffort);
            }
        }
        if self.manager || self.prompts() {
            inputs.push(Input::Request);
        }
        inputs
    }

    fn input(&self) -> Input {
        let inputs = self.inputs();
        inputs[self.field.min(inputs.len() - 1)]
    }

    fn arguments(&self) -> anyhow::Result<serde_json::Value> {
        if let Some(shared) = &self.shared {
            let provider = &self.provider;
            let mut value = serde_json::json!({"provider": provider,
                "person": shared.person, "project": shared.project});
            if let Some(model) = checked_model(&self.model)? {
                value["model"] = model.into();
            }
            if let Some(effort) = effort_name(provider, self.effort) {
                value["effort"] = effort.into();
            }
            return Ok(value);
        }
        anyhow::ensure!(
            !(self.manager && self.window),
            "A manager starts in its project's Agents tab, not a terminal window"
        );
        if let Some(reason) = self.harness_denied() {
            anyhow::bail!(harness_denied_words(
                &crate::harnesses::name(&self.provider),
                &reason
            ));
        }
        if let Some(login) = self.login()
            && let Some(reason) = &login.denied
        {
            anyhow::bail!(login_denied_words(&login.label, reason));
        }
        // Elsewhere: by the project's id, in its checkout there or a clone.
        if let Some((record, choice)) = self.place() {
            if let Some(reason) = &choice.reason {
                anyhow::bail!("It cannot start on {}: {}", choice.place, refusal(reason));
            }
            // A worktree the owner typed: by its folder, which the worker
            // files under the record; a name would route to a sandbox sharing it.
            if choice.place == HOST && self.typed_other_checkout() {
                let value = serde_json::json!({"provider": self.provider, "cwd": self.cwd.trim()});
                return self.launch_options(value);
            }
            // Here too in its checkout: a folder launch by a name its sandbox
            // shares would start in that sandbox. Here with none, in a clone.
            if self.elsewhere().is_some()
                || self.in_checkout_here()
                || self.here_instead().is_some()
            {
                let mut value = serde_json::json!({"provider": self.provider,
                    "project_id": record.record.id, "place": choice.place});
                if let Some(subdir) = self.subdir() {
                    value["subdir"] = subdir.into();
                }
                return self.launch_options(value);
            }
        }
        // Neither a project nor a folder: the worker starts a chat in Chats.
        let chat = self.chat();
        anyhow::ensure!(
            chat || self.window || !self.project.trim().is_empty(),
            "Enter a project name, or clear the folder to start a chat"
        );
        // A sandbox project's agent starts in its sandbox's clone, which
        // the worker chooses: a folder here is not needed.
        let in_sandbox = self.sandbox().is_some();
        anyhow::ensure!(
            chat || in_sandbox || std::path::Path::new(&self.cwd).is_absolute(),
            "Give the folder's full path, starting with /"
        );
        anyhow::ensure!(
            chat || in_sandbox || std::path::Path::new(&self.cwd).is_dir(),
            "{} is not an existing folder",
            self.cwd
        );
        let value = if chat {
            serde_json::json!({"provider": self.provider})
        } else if self.window {
            serde_json::json!({"provider": self.provider, "cwd": self.cwd, "placement": "terminal"})
        } else {
            serde_json::json!({"provider": self.provider, "project": self.project, "cwd": self.cwd})
        };
        self.launch_options(value)
    }

    /// The rest of a launch's arguments: its terminal, profile, model,
    /// effort, and a manager's team and request or an agent's first message.
    fn launch_options(&self, mut value: serde_json::Value) -> anyhow::Result<serde_json::Value> {
        if let Some(terminal) = &self.terminal {
            value["terminal"] = terminal.clone().into();
        }
        if self.profile > 0 {
            let profile = self.profiles().nth(self.profile - 1).ok_or_else(|| {
                anyhow::anyhow!("Selected profile is unavailable for this provider")
            })?;
            anyhow::ensure!(
                profile.model.is_none() || self.model.trim().is_empty(),
                "The profile {} names its model; leave Model on the default",
                profile.name
            );
            value["session_profile"] = serde_json::to_value(profile)?;
        }
        let provider = &self.provider;
        if let Some(model) = checked_model(&self.model)? {
            value["model"] = model.into();
        }
        if let Some(effort) = effort_name(provider, self.effort) {
            value["effort"] = effort.into();
        }
        // The login it runs on, as the Login row shows it; a sandbox's is its Sharing's.
        if let Some(login) = self.login() {
            value["login"] = serde_json::to_value(login.pick)?;
        }
        if self.manager {
            value["manager"] = true.into();
            // Only what was chosen; the rest stays the config's.
            let mut team = serde_json::Map::new();
            if let Some(model) = checked_model(&self.team_model)
                .map_err(|error| anyhow::anyhow!("Team model: {error}"))?
            {
                team.insert("model".into(), model.into());
            }
            if let Some(effort) = effort_name(provider, self.team_effort) {
                team.insert("effort".into(), effort.into());
            }
            if !team.is_empty() {
                value["team"] = serde_json::json!({provider: team});
            }
            if !self.members.is_empty() {
                value["members"] = self
                    .members
                    .iter()
                    .map(|member| member.key.as_str())
                    .collect::<Vec<_>>()
                    .into();
            }
            let task = self.task.trim();
            if !task.is_empty() {
                anyhow::ensure!(
                    task.len() <= MAX_TASK,
                    "The request is at most {} KiB",
                    MAX_TASK / 1024
                );
                value["task"] = task.into();
            }
        } else if self.prompts() {
            let prompt = self.task.trim();
            if !prompt.is_empty() {
                anyhow::ensure!(
                    prompt.len() <= MAX_TASK,
                    "The first message is at most {} KiB",
                    MAX_TASK / 1024
                );
                value["prompt"] = prompt.into();
            }
        }
        Ok(value)
    }

    /// A launch is out, other than one waiting for its clone, which goes on
    /// without the dialog.
    pub(crate) fn busy(&self) -> bool {
        self.receiver.is_some() && !self.cloning()
    }

    fn cloning(&self) -> bool {
        self.receiver.is_some() && self.cloning.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn set_pending_for_test(
        &mut self,
        receiver: mpsc::Receiver<Result<Launched, String>>,
    ) {
        self.dispatched = true;
        self.receiver = Some(receiver);
    }

    /// The launch outcome once known; `Ok(None)` started in a terminal window.
    /// A manager that started without its brief keeps the dialog open to say so.
    pub fn outcome(&mut self) -> Option<Result<Option<LaunchReceipt>, String>> {
        let result = match self.receiver.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("Launch worker disconnected".into()),
        };
        self.receiver = None;
        Some(match result {
            Ok(launched) => {
                if let Some(warning) = launched.warning {
                    self.warning = warning;
                }
                Ok(launched.receipt)
            }
            // A refusal started nothing: its message, without its code.
            Err(error) => {
                self.error = match refused(&error) {
                    Some(said) => said.to_owned(),
                    None => {
                        format!("{error}\nLaunch may have started. Inspect before trying again.")
                    }
                };
                Err(error)
            }
        })
    }

    pub fn paste(&mut self, text: &str) {
        if self.dispatched || self.confirming {
            return;
        }
        self.provisional = false;
        match self.input() {
            Input::Project if !self.window => self.project.push_str(&dialog::pasted_line(text)),
            Input::Folder => {
                self.folder_edited = true;
                self.cwd.push_str(&dialog::pasted_line(text));
            }
            Input::Model => self.model.push_str(dialog::pasted_line(text).trim()),
            Input::TeamModel => self.team_model.push_str(dialog::pasted_line(text).trim()),
            // A request may span lines; other control characters never reach it.
            Input::Request => self.task.extend(
                text.replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .chars()
                    .map(|c| {
                        if c.is_control() && c != '\n' && c != '\t' {
                            ' '
                        } else {
                            c
                        }
                    }),
            ),
            _ => {}
        }
    }

    // Returns true only when the dialog can be dismissed. Dispatch is one-shot:
    // errors may be uncertain and must never turn Enter into a duplicate launch.
    pub fn key(&mut self, key: KeyEvent, keys: &Keys, terminals: &Terminals) -> bool {
        let action = keys.action(key);
        if self.receiver.is_some() {
            return self.cloning() && matches!(action, Some(Action::Cancel | Action::Abort));
        }
        if matches!(action, Some(Action::Cancel | Action::Abort)) {
            return true;
        }
        if self.dispatched {
            return false;
        }
        // Anything but moving between fields is the owner's choice.
        if !matches!(action, Some(Action::NextProject | Action::PreviousProject)) {
            self.provisional = false;
        }
        if self.confirming {
            if action == Some(Action::Confirm) {
                match self.arguments() {
                    Ok(arguments) => {
                        let (sender, receiver) = mpsc::channel();
                        let terminals = terminals.clone();
                        // A first message waits for the agent to take input too.
                        let manager = self.manager || arguments.get("prompt").is_some();
                        let server = self.server.clone();
                        let cloning = self.cloning.clone();
                        let open: Weak<()> = Arc::downgrade(&self.open);
                        self.dispatched = true;
                        self.receiver = Some(receiver);
                        std::thread::spawn(move || {
                            // A manager's launch waits for it to take its brief, on a
                            // connection of its own so the chooser's calls never wait.
                            // One on a place with no checkout clones it first: it
                            // follows the clone's job, and the dialog may close.
                            let create = |server: &crate::server::Server| {
                                vendetta_protocol::rpc::projects::create_after_clone(
                                    |method, arguments| {
                                        if method == "jobs" {
                                            cloning.store(true, Ordering::Relaxed);
                                        }
                                        server.call(method, arguments)
                                    },
                                    arguments,
                                    CLONE_POLL,
                                )
                            };
                            let value = if manager {
                                crate::server::dedicated(terminals.socket())
                                    .and_then(|server| create(&server))
                            } else {
                                crate::server::shared(terminals.socket())
                                    .and_then(|server| create(&server))
                            };
                            let result = value
                                .and_then(|value| {
                                    launched(&value, |key| {
                                        // Closed while it cloned: nothing opens under the owner.
                                        anyhow::ensure!(
                                            open.upgrade().is_some(),
                                            "The dialog closed"
                                        );
                                        crate::sandboxes_ui::focus(terminals.socket(), &server, key)
                                    })
                                })
                                .map_err(|error| error.to_string());
                            let _ = sender.send(result);
                        });
                    }
                    Err(error) => {
                        self.error = error.to_string();
                        self.confirming = false;
                    }
                }
            }
            return false;
        }
        let input = self.input();
        let editing = matches!(
            input,
            Input::Project | Input::Folder | Input::Model | Input::TeamModel | Input::Request
        );
        if editing
            && let KeyCode::Char(c) = key.code
            && crate::keys::plain(&key)
        {
            self.paste(&c.to_string());
            return false;
        }
        let count = self.inputs().len();
        match action {
            Some(Action::NextProject) => self.field = (self.field + 1) % count,
            Some(Action::PreviousProject) => self.field = (self.field + count - 1) % count,
            Some(Action::Backspace) if editing => match input {
                Input::Folder => {
                    self.folder_edited = true;
                    self.cwd.pop();
                }
                Input::Model => {
                    self.model.pop();
                }
                Input::TeamModel => {
                    self.team_model.pop();
                }
                Input::Request => {
                    self.task.pop();
                }
                _ if !self.window => {
                    self.project.pop();
                }
                _ => {}
            },
            Some(Action::ClearInput) if editing => match input {
                Input::Folder => {
                    self.folder_edited = true;
                    self.cwd.clear();
                }
                Input::Model => self.model.clear(),
                Input::TeamModel => self.team_model.clear(),
                Input::Request => self.task.clear(),
                _ if !self.window => self.project.clear(),
                _ => {}
            },
            Some(Action::Expand | Action::Down | Action::Collapse | Action::Up) => {
                let backwards = matches!(action, Some(Action::Collapse | Action::Up));
                match input {
                    Input::Type if self.window => {
                        self.error = "A manager starts in its project's Agents tab, so this chooser, which starts agents in a new terminal window, cannot start one.".into();
                    }
                    Input::Type => {
                        self.manager = !self.manager;
                        self.error.clear();
                    }
                    Input::Provider => self.switch_provider(backwards),
                    Input::Place => {
                        self.cycle_place(backwards);
                        self.settle_place();
                    }
                    Input::Login => self.cycle_login(backwards),
                    Input::Model => {
                        let login = self.model_login();
                        self.model = cycled_model(&self.provider, login, &self.model, backwards);
                    }
                    Input::TeamModel => {
                        let login = self.model_login();
                        self.team_model =
                            cycled_model(&self.provider, login, &self.team_model, backwards);
                    }
                    Input::Effort => {
                        self.effort = cycled(self.effort, self.efforts().len() + 1, backwards);
                    }
                    Input::TeamEffort => {
                        self.team_effort =
                            cycled(self.team_effort, self.efforts().len() + 1, backwards);
                    }
                    Input::Profile => {
                        self.profile = cycled(self.profile, self.profiles().count() + 1, backwards);
                    }
                    _ => {}
                }
            }
            Some(Action::Confirm) => match self.arguments() {
                Ok(_) => {
                    self.confirming = true;
                    self.error.clear();
                }
                Err(error) => self.error = error.to_string(),
            },
            _ => {}
        }
        false
    }

    pub fn draw(&self, frame: &mut Frame, keys: &Keys) {
        let profile = self
            .profile
            .checked_sub(1)
            .and_then(|index| self.profiles().nth(index))
            .map_or("Existing environment", |profile| profile.name.as_str());
        let terminal_project = format!(
            "{} · new terminal window",
            vendetta_protocol::agent::project(&self.cwd)
        );
        let shared_project = self.shared.as_ref().map_or_else(String::new, |shared| {
            format!("{} · {}'s sandbox", shared.project, shared.by)
        });
        let place = self.place().map_or_else(String::new, |(record, choice)| {
            let words = place_words(choice);
            if choice.place == record.record.default_place {
                format!("{words} · default")
            } else {
                words
            }
        });
        let here = self.here_instead();
        let elsewhere = self.elsewhere().map(|(_, choice)| {
            if choice.reason.is_some() {
                return format!("none on {}", choice.place);
            }
            let checkout = choice
                .checkout
                .clone()
                .unwrap_or_else(|| "a new clone".into());
            match self.subdir() {
                Some(subdir) => format!(
                    "{}/{subdir} on {}",
                    checkout.trim_end_matches('/'),
                    choice.place
                ),
                None => format!("{checkout} on {}", choice.place),
            }
        });
        let effort =
            effort_name(&self.provider, self.effort).unwrap_or_else(|| "Default".to_owned());
        let fallback = crate::launch_options::team(&self.provider, self.project.trim());
        let team_effort = effort_name(&self.provider, self.team_effort)
            .unwrap_or_else(|| team_default(fallback.effort.as_deref()));
        let provider = crate::harnesses::name(&self.provider);
        let harness_denied = self.harness_denied();
        let provider_value = harness_denied.as_deref().map_or_else(
            || provider.clone(),
            |reason| harness_denied_words(&provider, reason),
        );
        let login_row = self.login_row();
        let login = self.login();
        let login_value = login
            .as_ref()
            .map_or_else(String::new, |login| match &login.denied {
                Some(reason) => login_denied_words(&login.label, reason),
                None => login.label.clone(),
            });
        // With nothing allowed here, the row says so rather than naming one.
        let none_allowed = !login_row.logins.is_empty()
            && login_row.logins.iter().all(|login| login.denied.is_some());
        let login_value = if none_allowed {
            "None allowed here".to_owned()
        } else {
            login_value
        };
        let editing = !self.confirming && !self.dispatched;
        let inputs = self.inputs();
        let focused = editing.then(|| self.field.min(inputs.len() - 1));
        let team_model = default_model(
            fallback.model.as_deref(),
            focused.is_some_and(|index| inputs[index] == Input::TeamModel),
        );
        // A suggested model shows by its name; a typed one as typed.
        let model_name = crate::launch_options::model_name(&self.provider, &self.model);
        let team_model_name = crate::launch_options::model_name(&self.provider, &self.team_model);
        let request = if self.manager {
            "Request"
        } else {
            "First message"
        };
        let fields: Vec<_> = inputs
            .iter()
            .enumerate()
            .map(|(index, input)| match input {
                Input::Type if self.window => {
                    dialog::Field::fixed("Type", "Agent · managers start in an Agents tab")
                }
                Input::Type => {
                    dialog::Field::choice("Type", if self.manager { "Manager" } else { "Agent" })
                }
                Input::Provider => dialog::Field::choice("Provider", &provider_value)
                    .muted(harness_denied.is_some()),
                Input::Login if login_row.logins.len() == 1 && !none_allowed => {
                    dialog::Field::fixed("Login", &login_value)
                }
                Input::Login => dialog::Field::choice("Login", &login_value).muted(
                    none_allowed || login.as_ref().is_some_and(|login| login.denied.is_some()),
                ),
                Input::Project if self.window => dialog::Field::fixed("Project", &terminal_project),
                Input::Project if self.shared.is_some() => {
                    dialog::Field::fixed("Project", &shared_project)
                }
                Input::Project if self.chat() && focused != Some(index) => {
                    dialog::Field::fixed("Project", "Chats · or type a project")
                }
                Input::Project => dialog::Field::text("Project", &self.project),
                Input::Place => dialog::Field::choice("Place", &place),
                Input::Folder if elsewhere.is_some() => {
                    dialog::Field::fixed("Folder", elsewhere.as_deref().unwrap_or_default())
                }
                Input::Folder if self.chat() && focused != Some(index) => {
                    dialog::Field::fixed("Folder", "a new folder in Chats")
                }
                Input::Folder => match &here {
                    Some(here) => dialog::Field::text("Folder", here).path(),
                    None => dialog::Field::text("Folder", &self.cwd).path(),
                },
                Input::Profile => dialog::Field::choice("Profile", profile),
                Input::Model if self.model.is_empty() && focused != Some(index) => {
                    dialog::Field::choice("Model", "Default")
                }
                Input::Model if self.model.is_empty() => {
                    dialog::Field::choice("Model", "Default · or type one")
                }
                Input::Model if model_name.is_some() => {
                    dialog::Field::choice("Model", model_name.as_deref().unwrap_or_default())
                }
                Input::Model => dialog::Field::text("Model", &self.model),
                Input::Effort => dialog::Field::choice("Effort", &effort),
                Input::TeamModel if self.team_model.is_empty() => {
                    dialog::Field::choice("Team model", &team_model)
                }
                Input::TeamModel if team_model_name.is_some() => dialog::Field::choice(
                    "Team model",
                    team_model_name.as_deref().unwrap_or_default(),
                ),
                Input::TeamModel => dialog::Field::text("Team model", &self.team_model),
                Input::TeamEffort => dialog::Field::choice("Team effort", &team_effort),
                Input::Request if self.task.is_empty() && focused != Some(index) => {
                    dialog::Field::fixed(request, "optional: what it should do first")
                }
                Input::Request => dialog::Field::text(request, &self.task),
            })
            .collect();
        let mut members = Vec::new();
        if !self.members.is_empty() {
            members.push(dialog::heading("Manages"));
            for member in self.members.iter().take(LISTED_MEMBERS) {
                members.push(Line::styled(
                    format!("  {}", member.name),
                    Style::default().fg(dialog::FG),
                ));
            }
            if self.members.len() > LISTED_MEMBERS {
                members.push(Line::styled(
                    format!("  and {} more", self.members.len() - LISTED_MEMBERS),
                    Style::default().fg(dialog::MUTED),
                ));
            }
        }
        let status = if self.cloning() {
            let place = self.place().map_or_else(
                || "its place".to_owned(),
                |(_, choice)| choice.place.clone(),
            );
            Some((
                format!(
                    "Cloning it on {place} first; it starts once the clone is done. Esc closes this; the clone and the launch go on."
                ),
                dialog::Tone::Info,
            ))
        } else if self.receiver.is_some() {
            Some((
                if self.manager {
                    "Starting the manager; it gets its brief once it takes input, within 30 seconds…"
                        .to_owned()
                } else if self.prompts() && !self.task.trim().is_empty() {
                    "Launching; it gets your first message once it takes input, within 30 seconds…"
                        .to_owned()
                } else {
                    "Launching; waiting for its receipt…".to_owned()
                },
                dialog::Tone::Info,
            ))
        } else if !self.warning.is_empty() {
            Some((self.warning.clone(), dialog::Tone::Warn))
        } else if !self.error.is_empty() {
            Some((self.error.clone(), dialog::Tone::Bad))
        } else if self.confirming {
            Some((
                self.review(&provider, &keys.label(Action::Confirm)),
                dialog::Tone::Warn,
            ))
        } else {
            None
        };
        let width = dialog::width_for(frame.area().width, 76);
        let status = status.map(|(text, tone)| dialog::status(&text, tone));
        let status_height = status.as_ref().map_or(0, |status| {
            status.line_count(width.saturating_sub(4)) as u16
        });
        let members_height = if members.is_empty() {
            0
        } else {
            members.len() as u16 + 1
        };
        let title = match (self.confirming, self.manager, self.members.len()) {
            (true, true, _) => "Launch this manager?".to_owned(),
            (true, false, _) => "Launch this agent?".to_owned(),
            (false, true, 0) => "New manager".to_owned(),
            (false, true, 1) => "New manager for 1 agent".to_owned(),
            (false, true, count) => format!("New manager for {count} agents"),
            (false, false, _) => "New agent".to_owned(),
        };
        let field_height = fields.len() as u16;
        let inner = dialog::modal(
            frame,
            &title,
            width,
            field_height
                + members_height
                + 4
                + if status_height > 0 {
                    status_height + 1
                } else {
                    0
                },
        );
        let areas = Layout::vertical([
            Constraint::Length(field_height),
            Constraint::Length(members_height),
            Constraint::Length(1),
            Constraint::Length(status_height),
            Constraint::Min(u16::from(status_height > 0)),
            Constraint::Length(1),
        ])
        .split(inner);
        frame.render_widget(
            Paragraph::new(dialog::fields(&fields, focused, editing, areas[0].width)),
            areas[0],
        );
        if members_height > 0 {
            let area = areas[1];
            frame.render_widget(
                Paragraph::new(members),
                Rect::new(area.x, area.y + 1, area.width, area.height - 1),
            );
        }
        if let Some(status) = status {
            frame.render_widget(status, areas[3]);
        }
        let hints = if self.receiver.is_some() {
            dialog::hints(&[(String::from("…"), "waiting; do not retry")])
        } else if !self.warning.is_empty() {
            dialog::action_hints(keys, &[(Action::Cancel, "close")])
        } else if self.dispatched {
            dialog::action_hints(keys, &[(Action::Cancel, "close; inspect before retrying")])
        } else if self.confirming {
            dialog::action_hints(
                keys,
                &[(Action::Confirm, "launch"), (Action::Cancel, "cancel")],
            )
        } else {
            let choices = keys.pair(Action::Collapse, Action::Expand);
            dialog::hints(&[
                (keys.label(Action::Confirm), "review"),
                (keys.label(Action::Cancel), "cancel"),
                (keys.label(Action::NextProject), "next field"),
                (choices, "change choice"),
            ])
        };
        frame.render_widget(Paragraph::new(hints), areas[5]);
    }
}

/// The fields of a manager's "Team model & effort".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TeamInput {
    Provider,
    Model,
    Effort,
}

type Reply = Result<serde_json::Value, String>;

/// "Team model & effort": what the agents an existing manager creates run
/// on, one provider at a time, read from and saved to its team.
pub struct TeamDialog {
    /// The manager's conversation.
    manager: String,
    name: String,
    /// Its project, whose workflows' team settings Default shows.
    project: String,
    /// The provider's id; empty while the worker lists none to launch.
    provider: String,
    /// The provider's team model; empty leaves it to the config.
    model: String,
    /// Its team effort, 1-based; 0 leaves it to the config.
    effort: usize,
    field: usize,
    /// Each provider's choice, as `team` or the last save gave them; `None`
    /// until the worker answers.
    choices: Option<serde_json::Value>,
    loading: Option<mpsc::Receiver<Reply>>,
    saving: Option<mpsc::Receiver<Reply>>,
    error: String,
}

/// Runs one worker call on the chooser's connection, off its thread.
fn call(
    terminals: &Terminals,
    method: &'static str,
    arguments: serde_json::Value,
) -> mpsc::Receiver<Reply> {
    let terminals = terminals.clone();
    crate::background(move || {
        crate::server::shared(terminals.socket())
            .and_then(|server| server.call(method, arguments))
            .map_err(|error| error.to_string())
    })
}

impl TeamDialog {
    /// The dialog for `manager`, named `name`, on the default provider; its
    /// fields fill once the worker reads its team.
    pub fn new(manager: String, name: String, project: String) -> Self {
        Self {
            manager,
            name,
            project,
            provider: crate::launch_options::default_provider(),
            model: String::new(),
            effort: 0,
            field: 0,
            choices: None,
            loading: None,
            saving: None,
            error: String::new(),
        }
    }

    /// Reads the manager's team from the worker.
    pub fn load(mut self, terminals: &Terminals) -> Self {
        self.loading = Some(call(
            terminals,
            "team",
            serde_json::json!({"manager": self.manager}),
        ));
        self
    }

    /// Whether a save is under way, which nothing cancels.
    pub(crate) fn busy(&self) -> bool {
        self.saving.is_some()
    }

    fn provider(&self) -> &str {
        &self.provider
    }

    fn inputs(&self) -> Vec<TeamInput> {
        let mut inputs = vec![TeamInput::Provider, TeamInput::Model];
        if !crate::harnesses::efforts(self.provider()).is_empty() {
            inputs.push(TeamInput::Effort);
        }
        inputs
    }

    fn input(&self) -> TeamInput {
        let inputs = self.inputs();
        inputs[self.field.min(inputs.len() - 1)]
    }

    /// Takes the team's choices and shows the provider's.
    fn take_choices(&mut self, choices: serde_json::Value) {
        self.choices = Some(choices);
        self.prefill();
    }

    /// The fields from the selected provider's choice.
    fn prefill(&mut self) {
        let choice = &self.choices.as_ref().unwrap_or(&serde_json::Value::Null)[&self.provider];
        let model = choice["model"].as_str().unwrap_or_default().to_owned();
        let effort = effort_index(&self.provider, choice["effort"].as_str());
        self.model = model;
        self.effort = effort;
    }

    /// The `set_team_choice` call for the shown provider: its whole pair, a
    /// default part left out.
    fn arguments(&self) -> anyhow::Result<serde_json::Value> {
        let provider = self.provider();
        let mut value = serde_json::json!({"manager": self.manager, "provider": provider});
        if let Some(model) = checked_model(&self.model)? {
            value["model"] = model.into();
        }
        if let Some(effort) = effort_name(provider, self.effort) {
            value["effort"] = effort.into();
        }
        Ok(value)
    }

    /// What a provider's agents run on, as a saved choice says.
    fn described(&self, provider: &str, choice: &serde_json::Value) -> String {
        let fallback = crate::launch_options::team(provider, &self.project);
        let part = |name: &str, fallback: Option<&str>| {
            choice[name]
                .as_str()
                .map_or_else(|| team_default(fallback).to_lowercase(), str::to_owned)
        };
        let mut text = format!("model {}", part("model", fallback.model.as_deref()));
        if !crate::harnesses::efforts(provider).is_empty() {
            text.push_str(&format!(
                ", effort {}",
                part("effort", fallback.effort.as_deref())
            ));
        }
        text
    }

    /// A finished save's notice for the footer, which closes the dialog;
    /// the team read in, or a refusal, keeps it open.
    pub fn outcome(&mut self) -> Option<String> {
        let received =
            |receiver: &Option<mpsc::Receiver<Reply>>| match receiver.as_ref()?.try_recv() {
                Ok(reply) => Some(reply),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("the chooser lost its call to the worker".into()))
                }
            };
        if let Some(reply) = received(&self.loading) {
            self.loading = None;
            match reply {
                Ok(team) => self.take_choices(team["choices"].clone()),
                Err(error) => self.error = format!("Could not read its team: {error}"),
            }
        }
        let reply = received(&self.saving)?;
        self.saving = None;
        match reply {
            Ok(reply) => {
                let provider = self.provider();
                Some(format!(
                    "{}'s new {} agents run on {}.",
                    self.name,
                    crate::harnesses::name(provider),
                    self.described(provider, &reply["choices"][provider])
                ))
            }
            Err(error) => {
                self.error = format!("Not saved: {error}");
                None
            }
        }
    }

    pub fn paste(&mut self, text: &str) {
        if self.saving.is_none() && self.choices.is_some() && self.input() == TeamInput::Model {
            self.model.push_str(dialog::pasted_line(text).trim());
            self.error.clear();
        }
    }

    /// Returns true when the dialog closes; never while a save is under way.
    pub fn key(&mut self, key: KeyEvent, keys: &Keys, terminals: &Terminals) -> bool {
        if self.saving.is_some() {
            return false;
        }
        let action = keys.action(key);
        if matches!(action, Some(Action::Cancel | Action::Abort)) {
            return true;
        }
        // Nothing changes before the team is known.
        if self.choices.is_none() {
            return false;
        }
        let input = self.input();
        if input == TeamInput::Model
            && let KeyCode::Char(c) = key.code
            && crate::keys::plain(&key)
        {
            self.paste(&c.to_string());
            return false;
        }
        let count = self.inputs().len();
        match action {
            Some(Action::NextProject) => {
                self.field = cycled(self.field.min(count - 1), count, false)
            }
            Some(Action::PreviousProject) => {
                self.field = cycled(self.field.min(count - 1), count, true);
            }
            Some(Action::Backspace) if input == TeamInput::Model => {
                self.model.pop();
            }
            Some(Action::ClearInput) if input == TeamInput::Model => self.model.clear(),
            Some(Action::Expand | Action::Down | Action::Collapse | Action::Up) => {
                let backwards = matches!(action, Some(Action::Collapse | Action::Up));
                match input {
                    TeamInput::Provider => {
                        self.provider = cycled_provider(&self.provider, backwards);
                        self.prefill();
                    }
                    TeamInput::Model => {
                        self.model = cycled_model(self.provider(), None, &self.model, backwards);
                    }
                    TeamInput::Effort => {
                        let count = crate::harnesses::efforts(self.provider()).len() + 1;
                        self.effort = cycled(self.effort, count, backwards);
                    }
                }
                self.error.clear();
            }
            Some(Action::Confirm) => match self.arguments() {
                Ok(arguments) => {
                    self.error.clear();
                    self.saving = Some(call(terminals, "set_team_choice", arguments));
                }
                Err(error) => self.error = error.to_string(),
            },
            _ => {}
        }
        false
    }

    pub fn draw(&self, frame: &mut Frame, keys: &Keys) {
        let provider = self.provider();
        let fallback = crate::launch_options::team(provider, &self.project);
        let inputs = self.inputs();
        let loaded = self.choices.is_some();
        let editing = loaded && self.saving.is_none();
        let focused = editing.then(|| self.field.min(inputs.len() - 1));
        let model = default_model(
            fallback.model.as_deref(),
            focused.is_some_and(|index| inputs[index] == TeamInput::Model),
        );
        let effort = effort_name(provider, self.effort)
            .unwrap_or_else(|| team_default(fallback.effort.as_deref()));
        let provider_name = crate::harnesses::name(provider);
        let model_name = crate::launch_options::model_name(provider, &self.model);
        let mut fields = vec![dialog::Field::fixed("Manager", &self.name)];
        fields.extend(inputs.iter().map(|input| match input {
            TeamInput::Provider => dialog::Field::choice("Provider", &provider_name),
            TeamInput::Model if !loaded => dialog::Field::fixed("Model", "…"),
            TeamInput::Model if self.model.is_empty() => dialog::Field::choice("Model", &model),
            TeamInput::Model if model_name.is_some() => {
                dialog::Field::choice("Model", model_name.as_deref().unwrap_or_default())
            }
            TeamInput::Model => dialog::Field::text("Model", &self.model),
            TeamInput::Effort if !loaded => dialog::Field::fixed("Effort", "…"),
            TeamInput::Effort => dialog::Field::choice("Effort", &effort),
        }));
        let (status, tone) = if self.saving.is_some() {
            ("Saving…".to_owned(), dialog::Tone::Info)
        } else if !self.error.is_empty() {
            (self.error.clone(), dialog::Tone::Bad)
        } else if self.loading.is_some() {
            ("Reading its team…".to_owned(), dialog::Tone::Info)
        } else {
            (
                format!(
                    "The {} agents {} creates run on these unless it names its own; Default is the configuration's.",
                    crate::harnesses::name(provider),
                    self.name
                ),
                dialog::Tone::Info,
            )
        };
        let width = dialog::width_for(frame.area().width, 76);
        let status = dialog::status(&status, tone);
        let status_height = status.line_count(width.saturating_sub(4)) as u16;
        let field_height = fields.len() as u16;
        let inner = dialog::modal(
            frame,
            "Team model & effort",
            width,
            field_height + status_height + 5,
        );
        let areas = Layout::vertical([
            Constraint::Length(field_height),
            Constraint::Length(1),
            Constraint::Length(status_height),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
        frame.render_widget(
            Paragraph::new(dialog::fields(
                &fields,
                focused.map(|index| index + 1),
                editing,
                areas[0].width,
            )),
            areas[0],
        );
        frame.render_widget(status, areas[2]);
        let hints = if self.saving.is_some() {
            dialog::hints(&[(String::from("…"), "saving")])
        } else if !loaded {
            dialog::action_hints(keys, &[(Action::Cancel, "close")])
        } else {
            let choices = keys.pair(Action::Collapse, Action::Expand);
            dialog::hints(&[
                (keys.label(Action::Confirm), "save"),
                (keys.label(Action::Cancel), "cancel"),
                (keys.label(Action::NextProject), "next field"),
                (choices, "change choice"),
            ])
        };
        frame.render_widget(Paragraph::new(hints), areas[4]);
    }
}

impl crate::ui::Screen for Dialog {
    fn busy(&self) -> bool {
        Dialog::busy(self)
    }

    fn key(
        &mut self,
        key: KeyEvent,
        context: &crate::ui::ScreenContext,
        terminals: &Terminals,
    ) -> crate::ui::Keyed {
        if !Dialog::key(self, key, context.keys, terminals) {
            crate::ui::Keyed::Stay
        } else {
            crate::ui::Keyed::Close
        }
    }

    fn paste(&mut self, text: &str) {
        Dialog::paste(self, text);
    }

    fn draw(&self, frame: &mut Frame, context: &crate::ui::ScreenContext) {
        Dialog::draw(self, frame, context.keys);
    }
}

impl crate::ui::Screen for TeamDialog {
    fn busy(&self) -> bool {
        TeamDialog::busy(self)
    }

    fn key(
        &mut self,
        key: KeyEvent,
        context: &crate::ui::ScreenContext,
        terminals: &Terminals,
    ) -> crate::ui::Keyed {
        if !TeamDialog::key(self, key, context.keys, terminals) {
            crate::ui::Keyed::Stay
        } else {
            crate::ui::Keyed::Close
        }
    }

    fn paste(&mut self, text: &str) {
        TeamDialog::paste(self, text);
    }

    fn draw(&self, frame: &mut Frame, context: &crate::ui::ScreenContext) {
        TeamDialog::draw(self, frame, context.keys);
    }
}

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
