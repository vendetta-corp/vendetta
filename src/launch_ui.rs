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
    Request,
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
    field: usize,
    confirming: bool,
    dispatched: bool,
    /// Start in a new `[launch] terminal` window instead of tmux.
    terminal: bool,
    /// The terminal host to start in, when not `[launch] host`.
    host: Option<String>,
    /// Start a manager, which gets a brief, instead of an ordinary agent.
    manager: bool,
    /// The tagged agents the new manager manages; with any, it is a manager.
    members: Vec<Member>,
    /// The owner's request, which the new manager's brief carries.
    task: String,
    receiver: Option<mpsc::Receiver<Result<Launched, String>>>,
    error: String,
    /// What went wrong after the launch, which still happened.
    warning: String,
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
            field: 0,
            confirming: false,
            dispatched: false,
            terminal: false,
            host: None,
            manager: false,
            members: Vec::new(),
            task: String::new(),
            receiver: None,
            error: String::new(),
            warning: String::new(),
        }
    }

    /// Launch in the host the chooser opened from.
    pub fn in_host(mut self, host: String) -> Self {
        self.host = Some(host);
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
    }

    fn efforts(&self) -> &'static [&'static str] {
        crate::harnesses::efforts(PROVIDERS[self.provider])
    }

    /// Switches provider, keeping the effort when the new one has it too.
    /// Models are each provider's own, so the model goes back to default.
    fn switch_provider(&mut self, backwards: bool) {
        let effort = self
            .effort
            .checked_sub(1)
            .and_then(|index| self.efforts().get(index).copied());
        let count = PROVIDERS.len();
        self.provider = (self.provider + if backwards { count - 1 } else { 1 }) % count;
        self.profile = 0;
        self.model.clear();
        self.effort = effort
            .and_then(|effort| self.efforts().iter().position(|e| *e == effort))
            .map_or(0, |index| index + 1);
    }

    /// The next suggested model after the current one, or before it; the
    /// provider's default is first.
    fn cycle_model(&mut self, backwards: bool) {
        let mut choices = vec![""];
        choices.extend(
            crate::harnesses::models(PROVIDERS[self.provider])
                .iter()
                .map(String::as_str),
        );
        let count = choices.len();
        let next = match choices.iter().position(|choice| *choice == self.model) {
            Some(index) => (index + if backwards { count - 1 } else { 1 }) % count,
            // A typed model leaves the list where it starts.
            None if backwards => count - 1,
            None => 0,
        };
        self.model = choices[next].to_owned();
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
        let model = self.model.trim();
        if !model.is_empty() {
            anyhow::ensure!(
                !model.starts_with('-') && !model.chars().any(char::is_whitespace),
                "A model is one word, not starting with -"
            );
            value["model"] = model.into();
        }
        if let Some(effort) = self
            .effort
            .checked_sub(1)
            .and_then(|index| self.efforts().get(index))
        {
            value["effort"] = (*effort).into();
        }
        if self.manager {
            value["manager"] = true.into();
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
                if let Some(reason) = launched.warning {
                    self.warning = format!(
                        "The manager started, but it did not take its brief: {reason}. Tell it what to do from its terminal or chat; nothing was retried."
                    );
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
                                    let warning = (value["briefed"] == false).then(|| {
                                        value["brief_error"]
                                            .as_str()
                                            .unwrap_or("no reason given")
                                            .to_owned()
                                    });
                                    if value["placement"] == "terminal" {
                                        return Ok(Launched {
                                            receipt: None,
                                            warning,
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
                                            target: field(
                                                "target",
                                                "Launch receipt has no exact target",
                                            )?,
                                            server_key: field(
                                                "server_key",
                                                "Launch receipt has no physical server",
                                            )?,
                                            launch_token: value["launch_token"]
                                                .as_str()
                                                .map(str::to_owned),
                                        }),
                                        warning,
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
            Input::Project | Input::Folder | Input::Model | Input::Request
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
                    Input::Model => self.cycle_model(backwards),
                    Input::Effort => {
                        let count = self.efforts().len() + 1;
                        self.effort = (self.effort + if backwards { count - 1 } else { 1 }) % count;
                    }
                    Input::Profile => {
                        let count = self.profiles().count() + 1;
                        self.profile =
                            (self.profile + if backwards { count - 1 } else { 1 }) % count;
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
        let effort = self
            .effort
            .checked_sub(1)
            .and_then(|index| self.efforts().get(index).copied())
            .unwrap_or("Default");
        let provider = dialog::provider_name(PROVIDERS[self.provider]);
        let editing = !self.confirming && !self.dispatched;
        let inputs = self.inputs();
        let focused = editing.then(|| self.field.min(inputs.len() - 1));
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
                warning: Some("The manager is not running".into()),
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
