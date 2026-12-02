//! The chooser's new-session dialog.

use crate::terminal::{Terminals, validate_session};
use crate::{
    dialog,
    keys::{Action, Keys},
    terminal::TerminalRef,
};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{prelude::*, widgets::Paragraph};
use std::sync::mpsc;

pub struct Dialog {
    name: String,
    cwd: String,
    field: usize,
    confirming: bool,
    dispatched: bool,
    receiver: Option<mpsc::Receiver<Result<TerminalRef, String>>>,
    error: String,
}

impl Dialog {
    pub fn new(cwd: String) -> Self {
        Self {
            name: String::new(),
            cwd,
            field: 0,
            confirming: false,
            dispatched: false,
            receiver: None,
            error: String::new(),
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.receiver.is_some()
    }

    #[cfg(test)]
    pub(crate) fn set_pending_for_test(
        &mut self,
        receiver: mpsc::Receiver<Result<TerminalRef, String>>,
    ) {
        self.dispatched = true;
        self.receiver = Some(receiver);
    }

    pub fn outcome(&mut self) -> Option<Result<TerminalRef, String>> {
        let result = match self.receiver.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("Session worker disconnected".into()),
        };
        self.receiver = None;
        if let Err(error) = &result {
            self.error = format!(
                "Creation uncertain. {error}\nSession may exist. Inspect before trying again."
            );
        }
        Some(result)
    }

    fn input(&mut self) -> &mut String {
        if self.field == 0 {
            &mut self.name
        } else {
            &mut self.cwd
        }
    }

    pub fn paste(&mut self, text: &str) {
        if !self.dispatched && !self.confirming {
            self.input().push_str(&dialog::pasted_line(text));
            self.error.clear();
        }
    }

    // Once dispatched, even an error is not permission to repeat creation.
    // Keep the dialog open until the worker returns so cancellation is unambiguous.
    pub fn key(&mut self, key: KeyEvent, keys: &Keys, terminals: &Terminals) -> bool {
        if self.receiver.is_some() {
            return false;
        }
        let action = keys.action(key);
        if matches!(action, Some(Action::Cancel | Action::Abort)) {
            return true;
        }
        if self.dispatched {
            return false;
        }
        if self.confirming {
            match action {
                Some(Action::Confirm) => match validate_session(&self.name, &self.cwd)
                    .and_then(|()| crate::sandboxes_ui::host_cwd(&self.cwd))
                {
                    Ok(()) => {
                        let (sender, receiver) = mpsc::channel();
                        let terminals = terminals.clone();
                        let name = self.name.clone();
                        let cwd = self.cwd.clone();
                        self.dispatched = true;
                        self.receiver = Some(receiver);
                        std::thread::spawn(move || {
                            let result = terminals
                                .create_session(&name, &cwd)
                                .map_err(|error| error.to_string());
                            let _ = sender.send(result);
                        });
                    }
                    Err(error) => {
                        self.error = error.to_string();
                        self.confirming = false;
                    }
                },
                Some(
                    Action::NextProject
                    | Action::PreviousProject
                    | Action::Backspace
                    | Action::ClearInput,
                ) => {
                    self.confirming = false;
                }
                _ => {}
            }
            return false;
        }
        // Command letters are literal field input, including rebound navigation keys.
        if let KeyCode::Char(c) = key.code
            && crate::keys::plain(&key)
        {
            self.input().push(c);
            self.error.clear();
            return false;
        }
        match action {
            Some(Action::NextProject | Action::PreviousProject) => self.field = 1 - self.field,
            Some(Action::Backspace) => {
                self.input().pop();
                self.error.clear();
            }
            Some(Action::ClearInput) => {
                self.input().clear();
                self.error.clear();
            }
            Some(Action::Confirm) => match validate_session(&self.name, &self.cwd)
                .and_then(|()| crate::sandboxes_ui::host_cwd(&self.cwd))
            {
                // tmux refuses a name in use; say so before anything is sent.
                // Names are compared, not targeted: a dot in a target names a pane.
                Ok(()) if terminals.session_named(&self.name) => {
                    self.error = format!(
                        "A session named {} already exists; choose another name.",
                        self.name
                    );
                }
                Ok(()) => {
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
        let fields = [
            dialog::Field::text("Name", &self.name),
            dialog::Field::text("Folder", &self.cwd).path(),
        ];
        let editing = !self.confirming && !self.dispatched;
        let title = if self.confirming {
            "Create this session?"
        } else {
            "New session"
        };
        let status = if self.receiver.is_some() {
            Some((
                "Creating; waiting for its receipt…".to_owned(),
                dialog::Tone::Info,
            ))
        } else if !self.error.is_empty() {
            Some((self.error.clone(), dialog::Tone::Bad))
        } else if self.confirming {
            Some((
                format!(
                    "Opens the new session. {} goes back to edit.",
                    keys.label(Action::NextProject)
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
        let inner = dialog::modal(
            frame,
            title,
            width,
            2 + 4
                + if status_height > 0 {
                    status_height + 1
                } else {
                    0
                },
        );
        let areas = Layout::vertical([
            Constraint::Length(2),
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
            dialog::action_hints(keys, &[(Action::Cancel, "close")])
        } else if self.confirming {
            dialog::action_hints(
                keys,
                &[
                    (Action::Confirm, "create"),
                    (Action::Cancel, "cancel"),
                    (Action::NextProject, "edit"),
                ],
            )
        } else {
            dialog::action_hints(
                keys,
                &[
                    (Action::Confirm, "review"),
                    (Action::Cancel, "cancel"),
                    (Action::NextProject, "next field"),
                ],
            )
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
        } else if context.keys.action(key) == Some(Action::Abort) {
            crate::ui::Keyed::Quit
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

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::empty())
    }

    #[test]
    fn literal_input_validation_review_and_cancel_never_dispatch() {
        let keys = Keys::default();
        let terminals = &crate::terminal::tests::terminals("/unused".into());
        let mut dialog = Dialog::new("/".into());
        dialog.key(key(KeyCode::Enter), &keys, terminals);
        assert!(!dialog.confirming && !dialog.error.is_empty());
        for c in "nNqsfhjkl".chars() {
            dialog.key(key(KeyCode::Char(c)), &keys, terminals);
        }
        dialog.paste(" space#");
        assert_eq!(dialog.name, "nNqsfhjkl space#");
        // Ctrl+u clears the field, as in search and rename.
        let clear = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
        dialog.key(clear, &keys, terminals);
        assert!(dialog.name.is_empty());
        dialog.paste("nNqsfhjkl space#");
        dialog.key(key(KeyCode::Tab), &keys, terminals);
        dialog.key(key(KeyCode::Backspace), &keys, terminals);
        dialog.paste("relative");
        dialog.key(key(KeyCode::Enter), &keys, terminals);
        assert!(!dialog.confirming && !dialog.error.is_empty());
        dialog.cwd = "/".into();
        dialog.key(key(KeyCode::Enter), &keys, terminals);
        assert!(dialog.confirming);
        dialog.paste("ignored");
        assert_eq!(dialog.cwd, "/");
        assert!(dialog.key(key(KeyCode::Esc), &keys, terminals));
        assert!(!dialog.dispatched && dialog.receiver.is_none());
    }

    #[test]
    fn a_name_in_use_is_caught_before_creating_even_with_a_dot() {
        let dir = crate::test_support::tempdir().unwrap();
        let socket = dir.path().join("owned.sock");
        let terminals = &crate::terminal::tests::terminals(socket.clone());
        let created = vendetta_tmux::Tmux {
            socket: socket.clone(),
        }
        .command()
        .args(["-f", "/dev/null", "new-session", "-d", "-s", "my.proj"])
        .status()
        .unwrap();
        assert!(created.success());
        // Older tmux makes the dot an underscore.
        let name = vendetta_tmux::Tmux {
            socket: socket.clone(),
        }
        .call(&["list-sessions", "-F", "#{session_name}"])
        .unwrap()
        .trim()
        .to_owned();
        let mut dialog = Dialog::new("/".into());
        dialog.paste(&name);
        dialog.key(key(KeyCode::Enter), &Keys::default(), terminals);
        let in_use = (dialog.confirming, dialog.error.clone());
        // What the host reported, should it not have seen the name.
        let seen = terminals
            .default_terminal()
            .and_then(|host| host.sessions())
            .map(|(_, sessions)| {
                sessions
                    .into_iter()
                    .map(|session| session.name)
                    .collect::<Vec<_>>()
            });
        dialog.name = "my".into();
        dialog.key(key(KeyCode::Enter), &Keys::default(), terminals);
        let _ = vendetta_tmux::Tmux { socket }
            .command()
            .arg("kill-server")
            .status();
        assert_eq!(
            in_use,
            (
                false,
                format!("A session named {name} already exists; choose another name.")
            ),
            "the host saw {seen:?}"
        );
        assert!(dialog.confirming, "a name only part of one is free");
    }

    #[test]
    fn pending_and_uncertain_creation_cannot_be_replayed() {
        let keys = Keys::default();
        let terminals = &crate::terminal::tests::terminals("/unused".into());
        let mut dialog = Dialog::new("/".into());
        let (sender, receiver) = mpsc::channel();
        dialog.dispatched = true;
        dialog.receiver = Some(receiver);
        assert!(!dialog.key(key(KeyCode::Esc), &keys, terminals));
        assert!(dialog.outcome().is_none());
        drop(sender);
        assert!(dialog.outcome().unwrap().is_err());
        assert!(!dialog.key(key(KeyCode::Enter), &keys, terminals));
        dialog.paste("ignored");
        assert!(dialog.name.is_empty());
        assert!(dialog.receiver.is_none());
        assert!(dialog.key(key(KeyCode::Esc), &keys, terminals));
    }

    #[test]
    fn configured_controls_navigate_and_review_without_dispatch() {
        let keys: Keys = toml::from_str(
            "confirm = ['F7']\nnext_project = ['F8']\nprevious_project = ['F9']\ncancel = ['F10']",
        )
        .unwrap();
        let terminals = &crate::terminal::tests::terminals("/unused".into());
        let mut dialog = Dialog::new("/".into());
        dialog.paste("session");
        dialog.key(key(KeyCode::F(8)), &keys, terminals);
        assert_eq!(dialog.field, 1);
        dialog.key(key(KeyCode::F(9)), &keys, terminals);
        assert_eq!(dialog.field, 0);
        dialog.key(key(KeyCode::F(7)), &keys, terminals);
        assert!(dialog.confirming);
        dialog.key(key(KeyCode::F(8)), &keys, terminals);
        assert!(!dialog.confirming);
        assert!(dialog.key(key(KeyCode::F(10)), &keys, terminals));
        assert!(!dialog.dispatched);
    }
}
