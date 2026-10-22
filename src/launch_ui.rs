use crate::{
    keys::{Action, Keys},
    session_profiles::Profile,
    tmux::{LaunchReceipt, Tmux},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use muxscope_protocol::Provider;
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Paragraph, Wrap},
};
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
            receiver: None,
            error: String::new(),
        }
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
            "Cwd must be absolute"
        );
        let mut value = if self.terminal {
            serde_json::json!({"provider": PROVIDERS[self.provider], "cwd": self.cwd, "placement": "terminal"})
        } else {
            serde_json::json!({"provider": PROVIDERS[self.provider], "project": self.project, "cwd": self.cwd})
        };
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
        match self.field {
            1 if !self.terminal => self.project.push_str(text),
            2 => self.cwd.push_str(text),
            _ => {}
        }
    }

    // Returns true only when the dialog can be dismissed. Dispatch is one-shot:
    // errors may be uncertain and must never turn Enter into a duplicate launch.
    pub fn key(&mut self, key: KeyEvent, keys: &Keys, tmux: &Tmux) -> bool {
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
                        let tmux = tmux.clone();
                        self.dispatched = true;
                        self.receiver = Some(receiver);
                        std::thread::spawn(move || {
                            let result =
                                crate::mcp_control::Control::new(crate::host::at(&tmux.socket))
                                    .call("create_agent", arguments)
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
        let block = Block::default().borders(Borders::ALL).title("New agent");
        let inner = block.inner(frame.area());
        frame.render_widget(block, frame.area());
        let profile = self
            .profile
            .checked_sub(1)
            .and_then(|index| self.profiles().nth(index))
            .map_or("Existing environment", |profile| profile.name.as_str());
        let terminal_project =
            format!("{} · new terminal window", crate::codex::project(&self.cwd));
        let fields = [
            ("Provider", PROVIDERS[self.provider].as_str()),
            (
                "Project",
                if self.terminal {
                    terminal_project.as_str()
                } else {
                    self.project.as_str()
                },
            ),
            ("Cwd", self.cwd.as_str()),
            ("Profile", profile),
        ];
        let field_height = if self.error.is_empty() { 4 } else { 1 };
        let areas = Layout::vertical([
            Constraint::Length(field_height),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
        let lines: Vec<Line> = fields
            .iter()
            .enumerate()
            .filter(|(i, _)| self.error.is_empty() || *i == self.field)
            .map(|(i, (label, value))| {
                let prefix = format!("{} {label}: ", if i == self.field { ">" } else { " " });
                let available = (inner.width as usize).saturating_sub(prefix.len());
                let suffix: String = value
                    .chars()
                    .rev()
                    .take(available)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                Line::styled(
                    format!("{prefix}{suffix}"),
                    if i == self.field {
                        Style::default().fg(Color::Cyan)
                    } else {
                        Style::default()
                    },
                )
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), areas[0]);
        let status = if self.receiver.is_some() {
            "Launching; waiting for receipt".to_owned()
        } else if !self.error.is_empty() {
            self.error.clone()
        } else if self.confirming {
            format!("Launch now? {} confirms", keys.label(Action::Confirm))
        } else {
            format!(
                "{} fields; {}/{} choices",
                keys.label(Action::NextProject),
                keys.label(Action::Collapse),
                keys.label(Action::Expand)
            )
        };
        frame.render_widget(Paragraph::new(status).wrap(Wrap { trim: false }), areas[1]);
        let controls = if self.receiver.is_some() {
            "Waiting; do not retry".into()
        } else if self.dispatched {
            format!("{} close; inspect before retry", keys.label(Action::Cancel))
        } else {
            format!(
                "{} review · {} cancel",
                keys.label(Action::Confirm),
                keys.label(Action::Cancel)
            )
        };
        frame.render_widget(Paragraph::new(controls), areas[2]);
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
        let tmux = Tmux {
            socket: "/unused".into(),
        };
        let mut dialog = Dialog::new("project".into(), "relative".into(), vec![]);
        dialog.key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
            &keys,
            &tmux,
        );
        assert!(!dialog.confirming && !dialog.dispatched && dialog.receiver.is_none());
        assert_eq!(dialog.error, "Cwd must be absolute");
        dialog.cwd = "/tmp".into();
        dialog.project = "  ".into();
        dialog.key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
            &keys,
            &tmux,
        );
        assert!(!dialog.confirming && !dialog.dispatched && dialog.receiver.is_none());
        assert_eq!(dialog.error, "Enter a project name");
    }

    #[test]
    fn cancelled_review_and_uncertain_result_do_not_dispatch() {
        let keys = Keys::default();
        let tmux = Tmux {
            socket: "/unused".into(),
        };
        let mut dialog = Dialog::new("project".into(), "/tmp".into(), vec![]);
        assert!(!dialog.key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
            &keys,
            &tmux
        ));
        assert!(dialog.confirming && !dialog.dispatched);
        assert!(dialog.key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::empty()),
            &keys,
            &tmux
        ));
        dialog.dispatched = true;
        dialog.confirming = false;
        assert!(!dialog.key(
            KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
            &keys,
            &tmux
        ));
        assert!(dialog.receiver.is_none());
    }
}
