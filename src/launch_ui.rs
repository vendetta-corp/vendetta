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

pub struct Dialog {
    provider: usize,
    project: String,
    cwd: String,
    profiles: Vec<Profile>,
    profile: usize,
    field: usize,
    confirming: bool,
    dispatched: bool,
    /// Start in a new `[launch] terminal` window instead of tmux.
    terminal: bool,
    /// The terminal host to start in, when not `[launch] host`.
    host: Option<String>,
    receiver: Option<mpsc::Receiver<Result<Option<LaunchReceipt>, String>>>,
    error: String,
}

impl Dialog {
    pub fn new(project: String, cwd: String, profiles: Vec<Profile>) -> Self {
        Self {
            provider: 0,
            project,
            cwd,
            profiles,
            profile: 0,
            field: 0,
            confirming: false,
            dispatched: false,
            terminal: false,
            host: None,
            receiver: None,
            error: String::new(),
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

    pub fn seed_provider(&mut self, provider: Provider) {
        self.provider = PROVIDERS
            .iter()
            .position(|candidate| *candidate == provider)
            .unwrap_or(0);
        self.profile = 0;
    }

    fn profiles(&self) -> impl Iterator<Item = &Profile> {
        self.profiles
            .iter()
            .filter(|p| p.provider.as_str() == PROVIDERS[self.provider].as_str())
    }

    fn arguments(&self) -> anyhow::Result<serde_json::Value> {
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
            value["session_profile"] = serde_json::to_value(profile)?;
        }
        Ok(value)
    }

    pub(crate) fn busy(&self) -> bool {
        self.receiver.is_some()
    }

    #[cfg(test)]
    pub(crate) fn set_pending_for_test(
        &mut self,
        receiver: mpsc::Receiver<Result<Option<LaunchReceipt>, String>>,
    ) {
        self.dispatched = true;
        self.receiver = Some(receiver);
    }

    /// The launch outcome once known; `Ok(None)` started in a terminal window.
    pub fn poll(&mut self) -> Option<Result<Option<LaunchReceipt>, String>> {
        let result = match self.receiver.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("Launch worker disconnected".into()),
        };
        self.receiver = None;
        if let Err(error) = &result {
            self.error = format!("{error}\nLaunch may have started. Inspect before trying again.");
        }
        Some(result)
    }

    pub fn paste(&mut self, text: &str) {
        if self.dispatched || self.confirming {
            return;
        }
        let text = dialog::pasted_line(text);
        match self.field {
            1 if !self.terminal => self.project.push_str(&text),
            2 => self.cwd.push_str(&text),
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
                        self.dispatched = true;
                        self.receiver = Some(receiver);
                        std::thread::spawn(move || {
                            let result = crate::server::shared(hosts.socket())
                                .and_then(|server| server.call("create_agent", arguments))
                                .and_then(|value| {
                                    if value["placement"] == "terminal" {
                                        return Ok(None);
                                    }
                                    Ok(Some(LaunchReceipt {
                                        target: value["target"]
                                            .as_str()
                                            .ok_or_else(|| {
                                                anyhow::anyhow!(
                                                    "Launch receipt has no exact target"
                                                )
                                            })?
                                            .to_owned(),
                                        server_key: value["server_key"]
                                            .as_str()
                                            .ok_or_else(|| {
                                                anyhow::anyhow!(
                                                    "Launch receipt has no physical server"
                                                )
                                            })?
                                            .to_owned(),
                                        launch_token: value["launch_token"]
                                            .as_str()
                                            .map(str::to_owned),
                                    }))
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
        let editing = matches!(self.field, 1 | 2);
        if editing
            && let KeyCode::Char(c) = key.code
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            self.paste(&c.to_string());
            return false;
        }
        match action {
            Some(Action::NextProject) => self.field = (self.field + 1) % 4,
            Some(Action::PreviousProject) => self.field = (self.field + 3) % 4,
            Some(Action::Backspace) if editing => {
                if self.field == 2 {
                    self.cwd.pop();
                } else if !self.terminal {
                    self.project.pop();
                }
            }
            Some(Action::ClearInput) if editing => {
                if self.field == 2 {
                    self.cwd.clear();
                } else if !self.terminal {
                    self.project.clear();
                }
            }
            Some(Action::Expand | Action::Down | Action::Collapse | Action::Up) => {
                let backwards = matches!(action, Some(Action::Collapse | Action::Up));
                if self.field == 0 {
                    let count = PROVIDERS.len();
                    self.provider = (self.provider + if backwards { count - 1 } else { 1 }) % count;
                    self.profile = 0;
                }
                if self.field == 3 {
                    let count = self.profiles().count() + 1;
                    self.profile = (self.profile + if backwards { count - 1 } else { 1 }) % count;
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
        let provider = dialog::provider_name(PROVIDERS[self.provider]);
        let fields = [
            dialog::Field::choice("Provider", provider),
            if self.terminal {
                dialog::Field::fixed("Project", &terminal_project)
            } else {
                dialog::Field::text("Project", &self.project)
            },
            dialog::Field::text("Folder", &self.cwd).path(),
            dialog::Field::choice("Profile", profile),
        ];
        let editing = !self.confirming && !self.dispatched;
        let status = if self.receiver.is_some() {
            Some((
                "Launching; waiting for its receipt…".to_owned(),
                dialog::Tone::Info,
            ))
        } else if !self.error.is_empty() {
            Some((self.error.clone(), dialog::Tone::Bad))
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
        let title = if self.confirming {
            "Launch this agent?"
        } else {
            "New agent"
        };
        let inner = dialog::modal(
            frame,
            title,
            width,
            4 + 4
                + if status_height > 0 {
                    status_height + 1
                } else {
                    0
                },
        );
        let areas = Layout::vertical([
            Constraint::Length(4),
            Constraint::Length(1),
            Constraint::Length(status_height),
            Constraint::Min(u16::from(status_height > 0)),
            Constraint::Length(1),
        ])
        .split(inner);
        frame.render_widget(
            Paragraph::new(dialog::fields(
                &fields,
                editing.then_some(self.field),
                editing,
                areas[0].width,
            )),
            areas[0],
        );
        if let Some(status) = status {
            frame.render_widget(status, areas[2]);
        }
        let hints = if self.receiver.is_some() {
            dialog::hints(&[(String::from("…"), "waiting; do not retry")])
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
        dialog.field = 1;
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
