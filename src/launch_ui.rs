//! The chooser's new-agent dialog: provider, model, effort, and team members.

use crate::host::{Host, Hosts};
use crate::{
    dialog,
    host::LaunchReceipt,
    keys::{Action, Keys},
    session_profiles::Profile,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use muxscope_protocol::Provider;
use ratatui::{prelude::*, widgets::Paragraph};
use std::sync::mpsc;

// Gemini and Aider remain discoverable, but have no shared launch policy.
use crate::providers::LAUNCHABLE as PROVIDERS;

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

/// Where a `create_agent` receipt says the agent started. A machine agent's
/// `server_key`, `target`, and `pane` are the machine's own, never a place
/// here: it opens through `open_machine`, the worker's `focus_machine_agent`.
fn launched(
    value: &serde_json::Value,
    open_machine: impl FnOnce(&str) -> anyhow::Result<crate::host::TerminalRef>,
) -> anyhow::Result<Launched> {
    let warning = (value["briefed"] == false).then(|| {
        let reason = value["brief_error"].as_str().unwrap_or("no reason given");
        format!(
            "The manager started, but it did not take its brief: {reason}. Tell it what to do from its terminal or chat; nothing was retried."
        )
    });
    if value["placement"] == "terminal" {
        return Ok(Launched {
            receipt: None,
            warning,
        });
    }
    // In another person's machine: nothing here opens it; it is listed once it starts.
    if value["shared"].is_object() {
        return Ok(Launched {
            receipt: None,
            warning: Some(
                "It started in its sharer's machine; it is listed here once it runs, and the apps open its chat."
                    .into(),
            ),
        });
    }
    if value["machine"].is_object() {
        let key = value["process_key"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Launch receipt has no process_key"))?;
        // It started; only opening it failed, which is said, never a reason to launch again.
        return Ok(match open_machine(key) {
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
                    "It started in its machine, which could not be opened: {}",
                    crate::machines_ui::refusal(&format!("{error:#}"))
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
    Folder,
    Profile,
    Model,
    Effort,
    TeamModel,
    TeamEffort,
    Request,
}

/// The provider's suggested model after `current`, or before it; the
/// provider's default, empty, is first. A typed model leaves the list where
/// it starts.
fn cycled_model(provider: Provider, current: &str, backwards: bool) -> String {
    let mut choices = vec![""];
    choices.extend(
        crate::harnesses::models(provider)
            .iter()
            .map(String::as_str),
    );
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

/// A provider's effort, 1-based; 0 is its default.
fn effort_name(provider: Provider, effort: usize) -> Option<&'static str> {
    effort
        .checked_sub(1)
        .and_then(|index| crate::harnesses::efforts(provider).get(index).copied())
}

/// `effort`'s place among `provider`'s efforts, 1-based; 0 when it has none
/// such.
fn effort_index(provider: Provider, effort: Option<&str>) -> usize {
    effort
        .and_then(|effort| {
            crate::harnesses::efforts(provider)
                .iter()
                .position(|known| *known == effort)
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

/// "Default", naming `[harnesses.PROVIDER] team`'s fallback when it has one.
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
    provider: usize,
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
    /// `[harnesses.PROVIDER] team`.
    team_model: String,
    /// A new manager's team effort, 1-based; 0 leaves it to the config.
    team_effort: usize,
    field: usize,
    confirming: bool,
    dispatched: bool,
    /// Start in a new `[launch] terminal` window instead of tmux.
    terminal: bool,
    /// The terminal host to start in, when not `[launch] host`.
    host: Option<String>,
    /// Start a manager, which gets a brief, instead of an ordinary agent.
    manager: bool,
    /// The host tmux server the chooser shows, where a machine agent's attach pane opens.
    server: String,
    /// The tagged agents the new manager manages; with any, it is a manager.
    members: Vec<Member>,
    /// The owner's request, which the new manager's brief carries.
    task: String,
    receiver: Option<mpsc::Receiver<Result<Launched, String>>>,
    error: String,
    /// What went wrong after the launch, which still happened.
    warning: String,
    /// Start in another person's shared project, as a collaborator.
    shared: Option<SharedProject>,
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
            provider: 0,
            project,
            cwd,
            profiles,
            profile: 0,
            model: String::new(),
            effort: 0,
            team_model: String::new(),
            team_effort: 0,
            field: 0,
            confirming: false,
            dispatched: false,
            terminal: false,
            host: None,
            server: String::new(),
            manager: false,
            members: Vec::new(),
            task: String::new(),
            receiver: None,
            error: String::new(),
            warning: String::new(),
            shared: None,
        }
    }

    /// Start in another person's shared project, in their machine: only the
    /// provider, model, and effort are this person's to choose.
    pub fn in_shared(mut self, shared: SharedProject) -> Self {
        self.shared = Some(shared);
        self
    }

    /// Launch in the host the chooser opened from.
    pub fn in_host(mut self, host: String) -> Self {
        self.host = Some(host);
        self
    }

    /// Open what starts in a machine through its attach pane on `server`.
    pub fn on_server(mut self, server: String) -> Self {
        self.server = server;
        self
    }

    /// Launch outside tmux; the project is then the git root of the cwd.
    pub fn in_terminal(mut self) -> Self {
        self.terminal = true;
        self
    }

    /// Start a manager of `members`, the tagged agents; the type is fixed.
    pub fn managing(mut self, members: Vec<Member>) -> Self {
        self.manager = true;
        self.members = members;
        self
    }

    /// Whether this launch starts a manager.
    pub fn manager(&self) -> bool {
        self.manager
    }

    /// Whether the launch happened with a warning the dialog still shows.
    pub fn warned(&self) -> bool {
        !self.warning.is_empty()
    }

    pub fn seed_provider(&mut self, provider: Provider) {
        self.provider = PROVIDERS
            .iter()
            .position(|candidate| *candidate == provider)
            .unwrap_or(0);
        self.profile = 0;
        self.model.clear();
        self.effort = 0;
        self.team_model.clear();
        self.team_effort = 0;
    }

    fn efforts(&self) -> &'static [&'static str] {
        crate::harnesses::efforts(PROVIDERS[self.provider])
    }

    /// Switches provider, keeping the efforts when the new one has them too.
    /// Models are each provider's own, so the models go back to default.
    fn switch_provider(&mut self, backwards: bool) {
        let old = PROVIDERS[self.provider];
        self.provider = cycled(self.provider, PROVIDERS.len(), backwards);
        let new = PROVIDERS[self.provider];
        self.profile = 0;
        self.model.clear();
        self.team_model.clear();
        self.effort = effort_index(new, effort_name(old, self.effort));
        self.team_effort = effort_index(new, effort_name(old, self.team_effort));
    }

    /// Whether the dialog asks for a new manager's team model and effort.
    fn asks_team(&self) -> bool {
        self.manager && !self.terminal
    }

    fn profiles(&self) -> impl Iterator<Item = &Profile> {
        self.profiles
            .iter()
            .filter(|p| p.provider.as_str() == PROVIDERS[self.provider].as_str())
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
        let mut inputs = vec![
            Input::Provider,
            Input::Project,
            Input::Folder,
            Input::Profile,
            Input::Model,
        ];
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
        if self.manager {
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
            let provider = PROVIDERS[self.provider];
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
            !(self.manager && self.terminal),
            "A manager starts in its project's Agents tab, not a terminal window"
        );
        anyhow::ensure!(
            self.terminal || !self.project.trim().is_empty(),
            "Enter a project name"
        );
        anyhow::ensure!(
            std::path::Path::new(&self.cwd).is_absolute(),
            "Give the folder's full path, starting with /"
        );
        anyhow::ensure!(
            std::path::Path::new(&self.cwd).is_dir(),
            "{} is not an existing folder",
            self.cwd
        );
        let mut value = if self.terminal {
            serde_json::json!({"provider": PROVIDERS[self.provider], "cwd": self.cwd, "placement": "terminal"})
        } else {
            serde_json::json!({"provider": PROVIDERS[self.provider], "project": self.project, "cwd": self.cwd})
        };
        if let Some(host) = &self.host {
            value["host"] = host.clone().into();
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
        let provider = PROVIDERS[self.provider];
        if let Some(model) = checked_model(&self.model)? {
            value["model"] = model.into();
        }
        if let Some(effort) = effort_name(provider, self.effort) {
            value["effort"] = effort.into();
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
                value["team"] = serde_json::json!({provider.as_str(): team});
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
        }
        Ok(value)
    }

    pub(crate) fn busy(&self) -> bool {
        self.receiver.is_some()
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
    pub fn poll(&mut self) -> Option<Result<Option<LaunchReceipt>, String>> {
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
            Err(error) => {
                self.error =
                    format!("{error}\nLaunch may have started. Inspect before trying again.");
                Err(error)
            }
        })
    }

    pub fn paste(&mut self, text: &str) {
        if self.dispatched || self.confirming {
            return;
        }
        match self.input() {
            Input::Project if !self.terminal => self.project.push_str(&dialog::pasted_line(text)),
            Input::Folder => self.cwd.push_str(&dialog::pasted_line(text)),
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
    pub fn key(&mut self, key: KeyEvent, keys: &Keys, hosts: &Hosts) -> bool {
        let action = keys.action(key);
        if self.receiver.is_some() {
            return false;
        }
        if matches!(action, Some(Action::Cancel | Action::Abort)) {
            return true;
        }
        if self.dispatched {
            return false;
        }
        if self.confirming {
            if action == Some(Action::Confirm) {
                match self.arguments() {
                    Ok(arguments) => {
                        let (sender, receiver) = mpsc::channel();
                        let hosts = hosts.clone();
                        let manager = self.manager;
                        let server = self.server.clone();
                        self.dispatched = true;
                        self.receiver = Some(receiver);
                        std::thread::spawn(move || {
                            // A manager's launch waits for it to take its brief, on a
                            // connection of its own so the chooser's calls never wait.
                            let value = if manager {
                                crate::server::dedicated(hosts.socket())
                                    .and_then(|server| server.call("create_agent", arguments))
                            } else {
                                crate::server::shared(hosts.socket())
                                    .and_then(|server| server.call("create_agent", arguments))
                            };
                            let result = value
                                .and_then(|value| {
                                    launched(&value, |key| {
                                        crate::machines_ui::focus(hosts.socket(), &server, key)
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
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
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
                _ if !self.terminal => {
                    self.project.pop();
                }
                _ => {}
            },
            Some(Action::ClearInput) if editing => match input {
                Input::Folder => self.cwd.clear(),
                Input::Model => self.model.clear(),
                Input::TeamModel => self.team_model.clear(),
                Input::Request => self.task.clear(),
                _ if !self.terminal => self.project.clear(),
                _ => {}
            },
            Some(Action::Expand | Action::Down | Action::Collapse | Action::Up) => {
                let backwards = matches!(action, Some(Action::Collapse | Action::Up));
                match input {
                    Input::Type if self.terminal => {
                        self.error = "A manager starts in its project's Agents tab, so this chooser, which starts agents in a new terminal window, cannot start one.".into();
                    }
                    Input::Type => {
                        self.manager = !self.manager;
                        self.error.clear();
                    }
                    Input::Provider => self.switch_provider(backwards),
                    Input::Model => {
                        self.model = cycled_model(PROVIDERS[self.provider], &self.model, backwards);
                    }
                    Input::TeamModel => {
                        self.team_model =
                            cycled_model(PROVIDERS[self.provider], &self.team_model, backwards);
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
        let terminal_project =
            format!("{} · new terminal window", crate::codex::project(&self.cwd));
        let shared_project = self.shared.as_ref().map_or_else(String::new, |shared| {
            format!("{} · {}'s machine", shared.project, shared.by)
        });
        let effort = effort_name(PROVIDERS[self.provider], self.effort).unwrap_or("Default");
        let fallback = crate::harnesses::team(PROVIDERS[self.provider]);
        let team_effort = effort_name(PROVIDERS[self.provider], self.team_effort)
            .map_or_else(|| team_default(fallback.effort.as_deref()), str::to_owned);
        let provider = dialog::provider_name(PROVIDERS[self.provider]);
        let editing = !self.confirming && !self.dispatched;
        let inputs = self.inputs();
        let focused = editing.then(|| self.field.min(inputs.len() - 1));
        let team_model = default_model(
            fallback.model.as_deref(),
            focused.is_some_and(|index| inputs[index] == Input::TeamModel),
        );
        let fields: Vec<_> = inputs
            .iter()
            .enumerate()
            .map(|(index, input)| match input {
                Input::Type if self.terminal => {
                    dialog::Field::fixed("Type", "Agent · a manager needs a host, not a window")
                }
                Input::Type => {
                    dialog::Field::choice("Type", if self.manager { "Manager" } else { "Agent" })
                }
                Input::Provider => dialog::Field::choice("Provider", provider),
                Input::Project if self.terminal => {
                    dialog::Field::fixed("Project", &terminal_project)
                }
                Input::Project if self.shared.is_some() => {
                    dialog::Field::fixed("Project", &shared_project)
                }
                Input::Project => dialog::Field::text("Project", &self.project),
                Input::Folder => dialog::Field::text("Folder", &self.cwd).path(),
                Input::Profile => dialog::Field::choice("Profile", profile),
                Input::Model if self.model.is_empty() && focused != Some(index) => {
                    dialog::Field::choice("Model", "Default")
                }
                Input::Model if self.model.is_empty() => {
                    dialog::Field::choice("Model", "Default · or type one")
                }
                Input::Model => dialog::Field::text("Model", &self.model),
                Input::Effort => dialog::Field::choice("Effort", effort),
                Input::TeamModel if self.team_model.is_empty() => {
                    dialog::Field::choice("Team model", &team_model)
                }
                Input::TeamModel => dialog::Field::text("Team model", &self.team_model),
                Input::TeamEffort => dialog::Field::choice("Team effort", &team_effort),
                Input::Request if self.task.is_empty() && focused != Some(index) => {
                    dialog::Field::fixed("Request", "optional: what it should do first")
                }
                Input::Request => dialog::Field::text("Request", &self.task),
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
        let status = if self.receiver.is_some() {
            Some((
                if self.manager {
                    "Starting the manager; it gets its brief once it takes input, within 30 seconds…"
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
        } else if self.confirming && self.manager {
            Some((
                format!(
                    "Starts {provider} in the project's Agents window as a manager{}, then sends it its brief: the manager instructions, its team, and your request. {} confirms.",
                    match self.members.len() {
                        0 => String::new(),
                        1 => " of 1 agent".to_owned(),
                        count => format!(" of {count} agents"),
                    },
                    keys.label(Action::Confirm)
                ),
                dialog::Tone::Warn,
            ))
        } else if self.confirming {
            Some((
                format!(
                    "Starts {provider} in {}. {} confirms.",
                    if self.terminal {
                        "a new terminal window"
                    } else {
                        "the project's Agents window"
                    },
                    keys.label(Action::Confirm)
                ),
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
            let choices = format!(
                "{}/{}",
                keys.label(Action::Collapse),
                keys.label(Action::Expand)
            );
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
    provider: usize,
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
    hosts: &Hosts,
    method: &'static str,
    arguments: serde_json::Value,
) -> mpsc::Receiver<Reply> {
    let (sender, receiver) = mpsc::channel();
    let hosts = hosts.clone();
    std::thread::spawn(move || {
        let result = crate::server::shared(hosts.socket())
            .and_then(|server| server.call(method, arguments))
            .map_err(|error| error.to_string());
        let _ = sender.send(result);
    });
    receiver
}

impl TeamDialog {
    /// The dialog for `manager`, named `name`, on the default provider; its
    /// fields fill once the worker reads its team.
    pub fn new(manager: String, name: String) -> Self {
        Self {
            manager,
            name,
            provider: PROVIDERS
                .iter()
                .position(|provider| *provider == crate::harnesses::default_provider())
                .unwrap_or(0),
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
    pub fn load(mut self, hosts: &Hosts) -> Self {
        self.loading = Some(call(
            hosts,
            "team",
            serde_json::json!({"manager": self.manager}),
        ));
        self
    }

    /// Whether a save is under way, which nothing cancels.
    pub(crate) fn busy(&self) -> bool {
        self.saving.is_some()
    }

    fn provider(&self) -> Provider {
        PROVIDERS[self.provider]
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
        let provider = self.provider();
        let choice = &self.choices.as_ref().unwrap_or(&serde_json::Value::Null)[provider.as_str()];
        self.model = choice["model"].as_str().unwrap_or_default().to_owned();
        self.effort = effort_index(provider, choice["effort"].as_str());
    }

    /// The `set_team_choice` call for the shown provider: its whole pair, a
    /// default part left out.
    fn arguments(&self) -> anyhow::Result<serde_json::Value> {
        let provider = self.provider();
        let mut value = serde_json::json!({"manager": self.manager, "provider": provider.as_str()});
        if let Some(model) = checked_model(&self.model)? {
            value["model"] = model.into();
        }
        if let Some(effort) = effort_name(provider, self.effort) {
            value["effort"] = effort.into();
        }
        Ok(value)
    }

    /// What a provider's agents run on, as a saved choice says.
    fn described(provider: Provider, choice: &serde_json::Value) -> String {
        let fallback = crate::harnesses::team(provider);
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
    pub fn poll(&mut self) -> Option<String> {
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
                    dialog::provider_name(provider),
                    Self::described(provider, &reply["choices"][provider.as_str()])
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
    pub fn key(&mut self, key: KeyEvent, keys: &Keys, hosts: &Hosts) -> bool {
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
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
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
                        self.provider = cycled(self.provider, PROVIDERS.len(), backwards);
                        self.prefill();
                    }
                    TeamInput::Model => {
                        self.model = cycled_model(self.provider(), &self.model, backwards);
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
                    self.saving = Some(call(hosts, "set_team_choice", arguments));
                }
                Err(error) => self.error = error.to_string(),
            },
            _ => {}
        }
        false
    }

    pub fn draw(&self, frame: &mut Frame, keys: &Keys) {
        let provider = self.provider();
        let fallback = crate::harnesses::team(provider);
        let inputs = self.inputs();
        let loaded = self.choices.is_some();
        let editing = loaded && self.saving.is_none();
        let focused = editing.then(|| self.field.min(inputs.len() - 1));
        let model = default_model(
            fallback.model.as_deref(),
            focused.is_some_and(|index| inputs[index] == TeamInput::Model),
        );
        let effort = effort_name(provider, self.effort)
            .map_or_else(|| team_default(fallback.effort.as_deref()), str::to_owned);
        let mut fields = vec![dialog::Field::fixed("Manager", &self.name)];
        fields.extend(inputs.iter().map(|input| match input {
            TeamInput::Provider => {
                dialog::Field::choice("Provider", dialog::provider_name(provider))
            }
            TeamInput::Model if !loaded => dialog::Field::fixed("Model", "…"),
            TeamInput::Model if self.model.is_empty() => dialog::Field::choice("Model", &model),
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
                    dialog::provider_name(provider),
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
            let choices = format!(
                "{}/{}",
                keys.label(Action::Collapse),
                keys.label(Action::Expand)
            );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_follow_provider_and_always_offer_inheritance() {
        let omp = Profile {
            name: "omp-reader".into(),
            ..Default::default()
        };
        let claude = Profile {
            name: "claude-reader".into(),
            provider: crate::session_profiles::Provider::Claude,
            ..Default::default()
        };
        let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![omp, claude]);
        dialog.seed_provider(Provider::Claude);
        assert_eq!(dialog.profiles().count(), 1);
        assert!(dialog.arguments().unwrap().get("session_profile").is_none());
        dialog.profile = 1;
        let args = dialog.arguments().unwrap();
        assert_eq!(args["provider"], "claude");
        assert_eq!(args["session_profile"]["name"], "claude-reader");
        assert_eq!(args["session_profile"]["provider"], "claude");
        dialog.seed_provider(Provider::Omp);
        assert_eq!(dialog.profile, 0);
        assert!(dialog.arguments().unwrap().get("session_profile").is_none());
        dialog.profile = 1;
        assert_eq!(
            dialog.arguments().unwrap()["session_profile"]["name"],
            "omp-reader"
        );
        dialog.seed_provider(Provider::Codex);
        assert_eq!(dialog.profiles().count(), 0);
        dialog.profile = 1;
        assert!(dialog.arguments().is_err());
    }
    #[test]
    fn terminal_launches_take_their_project_from_cwd() {
        let mut dialog = Dialog::new(String::new(), "/tmp".into(), vec![]).in_terminal();
        dialog.field = dialog
            .inputs()
            .iter()
            .position(|input| *input == Input::Project)
            .unwrap();
        dialog.paste("ignored");
        assert_eq!(dialog.project, "");
        assert_eq!(
            dialog.arguments().unwrap(),
            serde_json::json!({"provider": PROVIDERS[0], "cwd": "/tmp", "placement": "terminal"})
        );
        assert!(
            Dialog::new(String::new(), "/tmp".into(), vec![])
                .arguments()
                .is_err()
        );
    }

    #[test]
    fn invalid_input_cannot_reach_launch_confirmation() {
        let keys = Keys::default();
        let hosts = &Hosts::new("/unused".into());
        let mut dialog = Dialog::new("project".into(), "relative".into(), vec![]);
        dialog.key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
            &keys,
            hosts,
        );
        assert!(!dialog.confirming && !dialog.dispatched && dialog.receiver.is_none());
        assert_eq!(dialog.error, "Give the folder's full path, starting with /");
        dialog.cwd = "/nonexistent-muxscope-folder".into();
        dialog.key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
            &keys,
            hosts,
        );
        assert!(!dialog.confirming && !dialog.dispatched && dialog.receiver.is_none());
        assert_eq!(
            dialog.error,
            "/nonexistent-muxscope-folder is not an existing folder"
        );
        dialog.cwd = "/tmp".into();
        dialog.project = "  ".into();
        dialog.key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
            &keys,
            hosts,
        );
        assert!(!dialog.confirming && !dialog.dispatched && dialog.receiver.is_none());
        assert_eq!(dialog.error, "Enter a project name");
    }

    #[test]
    fn model_and_effort_follow_the_provider() {
        let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
        dialog.seed_provider(Provider::Claude);
        let at = |dialog: &Dialog, wanted| {
            dialog
                .inputs()
                .iter()
                .position(|input| *input == wanted)
                .unwrap()
        };
        let args = dialog.arguments().unwrap();
        assert!(args.get("model").is_none() && args.get("effort").is_none());
        // Suggestions cycle from the provider's default, both ways.
        dialog.field = at(&dialog, Input::Model);
        press(&mut dialog, KeyCode::Right);
        assert_eq!(dialog.model, "opus");
        press(&mut dialog, KeyCode::Left);
        assert_eq!(dialog.model, "");
        press(&mut dialog, KeyCode::Left);
        assert_eq!(dialog.model, "haiku");
        // Any other model may be typed.
        press(&mut dialog, KeyCode::Backspace);
        assert_eq!(dialog.model, "haik");
        dialog.model.clear();
        dialog.paste("-x");
        assert!(dialog.arguments().is_err());
        dialog.model = "claude-fable-5-1".into();
        dialog.field = at(&dialog, Input::Effort);
        press(&mut dialog, KeyCode::Right);
        press(&mut dialog, KeyCode::Right);
        press(&mut dialog, KeyCode::Right);
        let args = dialog.arguments().unwrap();
        assert_eq!(
            (&args["model"], &args["effort"]),
            (&"claude-fable-5-1".into(), &"high".into())
        );
        // Another provider keeps an effort it has, never the model.
        dialog.field = 0;
        press(&mut dialog, KeyCode::Right);
        assert_eq!(PROVIDERS[dialog.provider], Provider::OpenCode);
        assert!(!dialog.inputs().contains(&Input::Effort));
        assert!(dialog.arguments().unwrap().get("effort").is_none());
        assert_eq!(dialog.model, "");
        press(&mut dialog, KeyCode::Right);
        assert_eq!(PROVIDERS[dialog.provider], Provider::Codex);
        assert!(dialog.arguments().unwrap().get("effort").is_none());
        dialog.seed_provider(Provider::Omp);
        dialog.effort = 5;
        dialog.field = 0;
        press(&mut dialog, KeyCode::Left);
        assert_eq!(dialog.arguments().unwrap()["effort"], "high");
        // A profile that names its model leaves Model on the default.
        let profile = Profile {
            name: "fast".into(),
            model: Some("haiku".into()),
            provider: crate::session_profiles::Provider::Claude,
            ..Default::default()
        };
        let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![profile]);
        dialog.seed_provider(Provider::Claude);
        dialog.profile = 1;
        dialog.model = "opus".into();
        assert!(dialog.arguments().is_err());
    }

    fn press(dialog: &mut Dialog, code: KeyCode) -> bool {
        dialog.key(
            KeyEvent::new(code, KeyModifiers::empty()),
            &Keys::default(),
            &Hosts::new("/unused".into()),
        )
    }

    #[test]
    fn the_type_choice_starts_a_manager_with_an_optional_request() {
        let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
        // An ordinary launch's fields keep their places; the type follows them.
        assert_eq!(dialog.input(), Input::Provider);
        let typed = dialog
            .inputs()
            .iter()
            .position(|input| *input == Input::Type);
        assert_eq!(typed, Some(6));
        assert!(!dialog.inputs().contains(&Input::Request));
        assert!(dialog.arguments().unwrap().get("manager").is_none());
        dialog.field = 6;
        press(&mut dialog, KeyCode::Right);
        assert!(dialog.manager());
        assert_eq!(dialog.inputs().last(), Some(&Input::Request));
        // No request, no task; a manager may start with no members.
        let args = dialog.arguments().unwrap();
        assert_eq!(args["manager"], true);
        assert!(args.get("task").is_none() && args.get("members").is_none());
        dialog.field = dialog.inputs().len() - 1;
        for c in "Plan".chars() {
            press(&mut dialog, KeyCode::Char(c));
        }
        dialog.paste(" the\r\nrelease\u{7}");
        assert_eq!(dialog.task, "Plan the\nrelease ");
        assert_eq!(dialog.arguments().unwrap()["task"], "Plan the\nrelease");
        // Back to an ordinary agent: the request stays unsent.
        dialog.field = 6;
        press(&mut dialog, KeyCode::Left);
        assert!(!dialog.manager());
        let args = dialog.arguments().unwrap();
        assert!(args.get("manager").is_none() && args.get("task").is_none());
    }

    #[test]
    fn a_new_manager_takes_its_teams_model_and_effort() {
        let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
        dialog.seed_provider(Provider::Claude);
        let at = |dialog: &Dialog, wanted| {
            dialog
                .inputs()
                .iter()
                .position(|input| *input == wanted)
                .unwrap()
        };
        // An agent has no team.
        assert!(!dialog.inputs().contains(&Input::TeamModel));
        dialog.field = at(&dialog, Input::Type);
        press(&mut dialog, KeyCode::Right);
        assert!(dialog.manager());
        let type_at = at(&dialog, Input::Type);
        assert_eq!(
            dialog.inputs()[type_at..],
            [
                Input::Type,
                Input::TeamModel,
                Input::TeamEffort,
                Input::Request
            ]
        );
        // Left to the config, nothing is sent.
        assert!(dialog.arguments().unwrap().get("team").is_none());
        // The model cycles the suggestions or is typed; the effort cycles.
        dialog.field = at(&dialog, Input::TeamModel);
        press(&mut dialog, KeyCode::Right);
        assert_eq!(dialog.team_model, "opus");
        assert_eq!(dialog.model, "", "the manager's own model moved");
        assert_eq!(
            dialog.arguments().unwrap()["team"],
            serde_json::json!({"claude": {"model": "opus"}})
        );
        press(&mut dialog, KeyCode::Backspace);
        press(&mut dialog, KeyCode::Char('x'));
        dialog.field = at(&dialog, Input::TeamEffort);
        press(&mut dialog, KeyCode::Left);
        assert_eq!(
            dialog.arguments().unwrap()["team"],
            serde_json::json!({"claude": {"model": "opux", "effort": "max"}})
        );
        assert!(dialog.arguments().unwrap().get("effort").is_none());
        dialog.team_model = "-x".into();
        assert!(
            dialog
                .arguments()
                .unwrap_err()
                .to_string()
                .starts_with("Team model:")
        );
        dialog.team_model.clear();
        // Only the effort.
        assert_eq!(
            dialog.arguments().unwrap()["team"],
            serde_json::json!({"claude": {"effort": "max"}})
        );
        // Another provider keeps an effort it has, never the model.
        dialog.team_model = "opus".into();
        dialog.field = 0;
        press(&mut dialog, KeyCode::Left);
        assert_eq!(PROVIDERS[dialog.provider], Provider::Omp);
        assert_eq!(dialog.team_model, "");
        assert_eq!(
            dialog.arguments().unwrap()["team"],
            serde_json::json!({"omp": {"effort": "max"}})
        );
        // A provider with no efforts hides the team effort.
        dialog.seed_provider(Provider::OpenCode);
        assert!(dialog.inputs().contains(&Input::TeamModel));
        assert!(!dialog.inputs().contains(&Input::TeamEffort));
        assert!(dialog.arguments().unwrap().get("team").is_none());
        // Back to an agent: the team stays unsent.
        dialog.team_model = "big".into();
        dialog.field = at(&dialog, Input::Type);
        press(&mut dialog, KeyCode::Left);
        assert!(!dialog.inputs().contains(&Input::TeamModel));
        assert!(dialog.arguments().unwrap().get("team").is_none());
        // A terminal window starts no manager, so asks no team.
        let mut window = Dialog::new(String::new(), "/tmp".into(), vec![]).in_terminal();
        window.manager = true;
        assert!(!window.inputs().contains(&Input::TeamModel));
        assert_eq!(team_default(Some("high")), "Default (high)");
        assert_eq!(team_default(None), "Default");
    }

    #[test]
    fn a_new_managers_team_fields_render_after_its_type() {
        let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
        dialog.seed_provider(Provider::Claude);
        dialog.manager = true;
        let screen = rendered(|frame| dialog.draw(frame, &Keys::default()));
        let line = |label: &str| {
            screen
                .lines()
                .position(|line| line.contains(label))
                .unwrap_or_else(|| panic!("no {label}: {screen}"))
        };
        assert!(line("Type") < line("Team model"));
        assert!(line("Team model") < line("Team effort"));
        assert!(line("Team effort") < line("Request"));
        assert!(
            screen
                .lines()
                .nth(line("Team effort"))
                .unwrap()
                .contains("Default")
        );
    }

    fn rendered(draw: impl FnOnce(&mut Frame)) -> String {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 40)).unwrap();
        terminal.draw(draw).unwrap();
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn press_team(dialog: &mut TeamDialog, code: KeyCode) -> bool {
        dialog.key(
            KeyEvent::new(code, KeyModifiers::empty()),
            &Keys::default(),
            &Hosts::new("/unused".into()),
        )
    }

    #[test]
    fn a_managers_team_dialog_shows_and_saves_each_providers_choice() {
        let mut dialog = TeamDialog::new("k-1".into(), "Lead".into());
        // The configured default provider first.
        assert_eq!(dialog.provider(), crate::harnesses::default_provider());
        assert_eq!(dialog.provider(), Provider::Claude);
        // Nothing changes or saves before the team is read.
        press_team(&mut dialog, KeyCode::Right);
        press_team(&mut dialog, KeyCode::Enter);
        assert!(!dialog.busy() && dialog.provider() == Provider::Claude);
        assert!(rendered(|frame| dialog.draw(frame, &Keys::default())).contains("…"));
        dialog.take_choices(serde_json::json!({
            "claude": {"model": "opus", "effort": "high"},
            "omp": {"effort": "low"},
        }));
        assert_eq!((dialog.model.as_str(), dialog.effort), ("opus", 3));
        assert_eq!(
            dialog.arguments().unwrap(),
            serde_json::json!({"manager": "k-1", "provider": "claude", "model": "opus", "effort": "high"})
        );
        // Another provider shows its own choice; one with none, the defaults.
        press_team(&mut dialog, KeyCode::Left);
        assert_eq!(dialog.provider(), Provider::Omp);
        assert_eq!((dialog.model.as_str(), dialog.effort), ("", 3));
        assert_eq!(
            dialog.arguments().unwrap(),
            serde_json::json!({"manager": "k-1", "provider": "omp", "effort": "low"})
        );
        press_team(&mut dialog, KeyCode::Left);
        assert_eq!(dialog.provider(), Provider::Codex);
        assert_eq!(
            dialog.arguments().unwrap(),
            serde_json::json!({"manager": "k-1", "provider": "codex"})
        );
        // OpenCode takes no effort, so shows none.
        press_team(&mut dialog, KeyCode::Left);
        assert_eq!(dialog.provider(), Provider::OpenCode);
        assert!(!dialog.inputs().contains(&TeamInput::Effort));
        let screen = rendered(|frame| dialog.draw(frame, &Keys::default()));
        assert!(!screen.contains("Effort"), "{screen}");
        // Back on Claude: the model is typed, the effort cycled to default.
        press_team(&mut dialog, KeyCode::Left);
        assert_eq!(dialog.provider(), Provider::Claude);
        press_team(&mut dialog, KeyCode::Tab);
        press_team(&mut dialog, KeyCode::Backspace);
        press_team(&mut dialog, KeyCode::Char('x'));
        dialog.paste("-y");
        assert_eq!(dialog.model, "opux-y");
        press_team(&mut dialog, KeyCode::Tab);
        for _ in 0..3 {
            press_team(&mut dialog, KeyCode::Left);
        }
        assert_eq!(dialog.effort, 0);
        let screen = rendered(|frame| dialog.draw(frame, &Keys::default()));
        assert!(screen.contains("Default"), "{screen}");
        assert_eq!(
            dialog.arguments().unwrap(),
            serde_json::json!({"manager": "k-1", "provider": "claude", "model": "opux-y"})
        );
        // A refusal keeps the dialog and its values; nothing cancels a save.
        let (sender, receiver) = mpsc::channel();
        dialog.saving = Some(receiver);
        assert!(!press_team(&mut dialog, KeyCode::Esc));
        sender
            .send(Err("claude's effort is one of low".into()))
            .unwrap();
        assert_eq!(dialog.poll(), None);
        assert!(!dialog.busy());
        assert_eq!(dialog.error, "Not saved: claude's effort is one of low");
        assert_eq!(dialog.model, "opux-y");
        let screen = rendered(|frame| dialog.draw(frame, &Keys::default()));
        assert!(screen.contains("Not saved"), "{screen}");
        // A save closes it with what the provider's agents now run on.
        let (sender, receiver) = mpsc::channel();
        dialog.saving = Some(receiver);
        sender
            .send(Ok(
                serde_json::json!({"manager": "k-1", "choices": {"claude": {"model": "opux-y"}}}),
            ))
            .unwrap();
        assert_eq!(
            dialog.poll().as_deref(),
            Some("Lead's new Claude Code agents run on model opux-y, effort default.")
        );
        // A model that is no word is refused before anything is sent.
        dialog.model = "two words".into();
        press_team(&mut dialog, KeyCode::Enter);
        assert!(!dialog.busy());
        assert_eq!(dialog.error, "A model is one word, not starting with -");
        assert!(press_team(&mut dialog, KeyCode::Esc));
    }

    #[test]
    fn tagged_agents_fix_the_type_and_a_terminal_cannot_start_a_manager() {
        let members = vec![
            Member {
                key: "omp:one".into(),
                name: "One".into(),
            },
            Member {
                key: "codex:two".into(),
                name: "Two".into(),
            },
        ];
        let dialog = Dialog::new("project".into(), "/tmp".into(), vec![]).managing(members);
        assert_eq!(dialog.input(), Input::Provider);
        assert!(!dialog.inputs().contains(&Input::Type));
        assert_eq!(
            dialog.arguments().unwrap()["members"],
            serde_json::json!(["omp:one", "codex:two"])
        );
        let mut window = Dialog::new(String::new(), "/tmp".into(), vec![]).in_terminal();
        window.field = 6;
        press(&mut window, KeyCode::Right);
        assert!(!window.manager());
        assert!(
            window.error.contains("cannot start one"),
            "{}",
            window.error
        );
        window.manager = true;
        assert!(window.arguments().is_err());
    }

    #[test]
    fn a_shared_project_launch_names_its_sharer_and_opens_nothing_here() {
        let mut dialog =
            Dialog::new(String::new(), String::new(), Vec::new()).in_shared(SharedProject {
                person: "georgi".into(),
                project: "groceries".into(),
                by: "Georgi".into(),
            });
        dialog.seed_provider(Provider::Claude);
        assert!(!dialog.inputs().contains(&Input::Folder));
        let arguments = dialog.arguments().unwrap();
        assert_eq!(arguments["person"], "georgi");
        assert_eq!(arguments["project"], "groceries");
        assert_eq!(arguments["provider"], "claude");
        assert!(arguments.get("cwd").is_none());
        let screen = rendered(|frame| dialog.draw(frame, &Keys::default()));
        assert!(screen.contains("groceries · Georgi's machine"), "{screen}");
        let started = launched(
            &serde_json::json!({"machine": {"name": "groceries"},
                "process_key": "k", "shared": {"person": "georgi"}}),
            |_| panic!("nothing of another person's opens here"),
        )
        .unwrap();
        assert!(started.receipt.is_none());
        assert!(started.warning.unwrap().contains("sharer's machine"));
    }

    #[test]
    fn a_machine_agent_opens_through_its_attach_pane_never_its_own_receipt() {
        let receipt = serde_json::json!({
            "machine": {"name": "g", "state": "running", "target": "$9:@9.%9", "pane": "%9"},
            "process_key": "muxscope:machine:v1/1:g/5:inner",
            "server_key": "host,1",
            "target": "$1:@2.%41",
            "pane": "%41",
        });
        let mut asked = None;
        let opened = launched(&receipt, |key| {
            asked = Some(key.to_owned());
            Ok(crate::host::TerminalRef::new(
                "host,1".into(),
                "$1:@2.%3".into(),
            ))
        })
        .unwrap();
        assert_eq!(asked.as_deref(), Some("muxscope:machine:v1/1:g/5:inner"));
        let receipt = opened.receipt.unwrap();
        assert_eq!(
            (receipt.server_key.as_str(), receipt.target.as_str()),
            ("host,1", "$1:@2.%3")
        );

        // Opening refused, it says so and opens nothing; a host launch never asks the machine.
        let refused = launched(
            &serde_json::json!({"machine": {"name": "g"}, "process_key": "k"}),
            |_| anyhow::bail!("machine_unreachable: The machine g is not answering."),
        )
        .unwrap();
        assert!(refused.receipt.is_none());
        let warning = refused.warning.unwrap();
        assert!(
            warning.ends_with(": The machine g is not answering."),
            "{warning}"
        );
        let host = launched(
            &serde_json::json!({"server_key": "host,1", "target": "$1:@1.%1"}),
            |_| panic!("a host agent is never a machine's"),
        )
        .unwrap();
        assert_eq!(host.receipt.unwrap().target, "$1:@1.%1");
    }

    #[test]
    fn a_manager_without_its_brief_says_so_and_never_launches_again() {
        let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]).managing(vec![]);
        let (sender, receiver) = mpsc::channel();
        dialog.set_pending_for_test(receiver);
        sender
            .send(Ok(Launched {
                receipt: Some(LaunchReceipt {
                    target: "$1:@1.%1".into(),
                    server_key: "test,1".into(),
                    launch_token: None,
                }),
                warning: Some(
                    "The manager started, but it did not take its brief: The manager is not running."
                        .into(),
                ),
            }))
            .unwrap();
        assert!(matches!(dialog.poll(), Some(Ok(Some(_)))));
        assert!(dialog.warned());
        assert!(dialog.warning.contains("The manager is not running"));
        assert!(!press(&mut dialog, KeyCode::Enter));
        assert!(!dialog.busy());
        assert!(press(&mut dialog, KeyCode::Esc));
    }

    #[test]
    fn cancelled_review_and_uncertain_result_do_not_dispatch() {
        let keys = Keys::default();
        let hosts = &Hosts::new("/unused".into());
        let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
        assert!(!dialog.key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
            &keys,
            hosts
        ));
        assert!(dialog.confirming && !dialog.dispatched);
        assert!(dialog.key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::empty()),
            &keys,
            hosts
        ));
        dialog.dispatched = true;
        dialog.confirming = false;
        assert!(!dialog.key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
            &keys,
            hosts
        ));
        assert!(dialog.receiver.is_none());
    }
}
