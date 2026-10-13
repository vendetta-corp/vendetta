use crate::{
    keys::{Action, Keys},
    tmux::{TerminalRef, Tmux, validate_session},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Paragraph, Wrap},
};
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

    pub fn poll(&mut self) -> Option<Result<TerminalRef, String>> {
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
            self.input().push_str(text);
            self.error.clear();
        }
    }

    // Once dispatched, even an error is not permission to repeat creation.
    // Keep the dialog open until the worker returns so cancellation is unambiguous.
    pub fn key(&mut self, key: KeyEvent, keys: &Keys, tmux: &Tmux) -> bool {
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
                Some(Action::Confirm) => match validate_session(&self.name, &self.cwd) {
                    Ok(()) => {
                        let (sender, receiver) = mpsc::channel();
                        let tmux = tmux.clone();
                        let name = self.name.clone();
                        let cwd = self.cwd.clone();
                        self.dispatched = true;
                        self.receiver = Some(receiver);
                        std::thread::spawn(move || {
                            let result = tmux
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
                Some(Action::NextProject | Action::PreviousProject | Action::Backspace) => {
                    self.confirming = false;
                }
                _ => {}
            }
            return false;
        }
        // Command letters are literal field input, including rebound navigation keys.
        if let KeyCode::Char(c) = key.code
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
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
            Some(Action::Confirm) => match validate_session(&self.name, &self.cwd) {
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
        let block = Block::default().borders(Borders::ALL).title("New session");
        let inner = block.inner(frame.area());
        frame.render_widget(block, frame.area());
        let controls = if self.receiver.is_some() {
            "Waiting; do not retry".to_owned()
        } else if self.dispatched {
            format!("{} close", keys.label(Action::Cancel))
        } else {
            format!(
                "{} {} · {} cancel",
                keys.label(Action::Confirm),
                if self.confirming { "create" } else { "review" },
                keys.label(Action::Cancel)
            )
        };
        let controls = Paragraph::new(controls).wrap(Wrap { trim: false });
        let control_height = controls.line_count(inner.width).min(2) as u16;
        let fields = [("Name", self.name.as_str()), ("Cwd", self.cwd.as_str())];
        let full_fields = self.confirming.then(|| {
            let lines = fields.iter().enumerate().map(|(i, (label, value))| {
                Line::styled(
                    format!(
                        "{} {label}: {value}",
                        if i == self.field { ">" } else { " " }
                    ),
                    if i == self.field {
                        Style::default().fg(Color::Cyan)
                    } else {
                        Style::default()
                    },
                )
            });
            Paragraph::new(lines.collect::<Vec<_>>()).wrap(Wrap { trim: false })
        });
        let full_height = full_fields
            .as_ref()
            .map_or(0, |fields| fields.line_count(inner.width));
        let available = inner.height.saturating_sub(control_height + 1);
        let full_fields = full_fields.filter(|_| full_height <= usize::from(available));
        let field_height = if full_fields.is_some() {
            full_height as u16
        } else if !self.error.is_empty() || available < 2 {
            1
        } else {
            2
        };
        let areas = Layout::vertical([
            Constraint::Length(field_height),
            Constraint::Min(1),
            Constraint::Length(control_height),
        ])
        .split(inner);
        if let Some(full_fields) = full_fields {
            frame.render_widget(full_fields, areas[0]);
        } else {
            let lines = fields
                .iter()
                .enumerate()
                .filter(|(i, _)| field_height > 1 || *i == self.field)
                .map(|(i, (label, value))| {
                    let prefix = format!("{} {label}: ", if i == self.field { ">" } else { " " });
                    let width = usize::from(inner.width).saturating_sub(prefix.len());
                    let truncated = Line::raw(*value).width() > width;
                    let mut start = value.len();
                    let mut used = 0;
                    for (index, c) in value.char_indices().rev() {
                        let character_width =
                            Span::raw(&value[index..index + c.len_utf8()]).width();
                        if used + character_width > width.saturating_sub(usize::from(truncated)) {
                            break;
                        }
                        used += character_width;
                        start = index;
                    }
                    let suffix = &value[start..];
                    Line::styled(
                        format!("{prefix}{}{suffix}", if truncated { "…" } else { "" }),
                        if i == self.field {
                            Style::default().fg(Color::Cyan)
                        } else {
                            Style::default()
                        },
                    )
                });
            frame.render_widget(Paragraph::new(lines.collect::<Vec<_>>()), areas[0]);
        }
        let status = if self.receiver.is_some() {
            "Creating; waiting for receipt".to_owned()
        } else if !self.error.is_empty() {
            self.error.clone()
        } else if self.confirming {
            format!(
                "Create session now? {} edits",
                keys.label(Action::NextProject)
            )
        } else {
            format!(
                "{}/{} fields",
                keys.label(Action::NextProject),
                keys.label(Action::PreviousProject)
            )
        };
        frame.render_widget(Paragraph::new(status).wrap(Wrap { trim: false }), areas[1]);
        frame.render_widget(controls, areas[2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::empty())
    }

    #[test]
    fn literal_input_validation_review_and_cancel_never_dispatch() {
        let keys = Keys::default();
        let tmux = Tmux {
            socket: "/unused".into(),
        };
        let mut dialog = Dialog::new("/".into());
        dialog.key(key(KeyCode::Enter), &keys, &tmux);
        assert!(!dialog.confirming && !dialog.error.is_empty());
        for c in "nNqsfhjkl".chars() {
            dialog.key(key(KeyCode::Char(c)), &keys, &tmux);
        }
        dialog.paste(" space#");
        assert_eq!(dialog.name, "nNqsfhjkl space#");
        dialog.key(key(KeyCode::Tab), &keys, &tmux);
        dialog.key(key(KeyCode::Backspace), &keys, &tmux);
        dialog.paste("relative");
        dialog.key(key(KeyCode::Enter), &keys, &tmux);
        assert!(!dialog.confirming && !dialog.error.is_empty());
        dialog.cwd = "/".into();
        dialog.key(key(KeyCode::Enter), &keys, &tmux);
        assert!(dialog.confirming);
        dialog.paste("ignored");
        assert_eq!(dialog.cwd, "/");
        assert!(dialog.key(key(KeyCode::Esc), &keys, &tmux));
        assert!(!dialog.dispatched && dialog.receiver.is_none());
    }

    #[test]
    fn pending_and_uncertain_creation_cannot_be_replayed() {
        let keys = Keys::default();
        let tmux = Tmux {
            socket: "/unused".into(),
        };
        let mut dialog = Dialog::new("/".into());
        let (sender, receiver) = mpsc::channel();
        dialog.dispatched = true;
        dialog.receiver = Some(receiver);
        assert!(!dialog.key(key(KeyCode::Esc), &keys, &tmux));
        assert!(dialog.poll().is_none());
        drop(sender);
        assert!(dialog.poll().unwrap().is_err());
        assert!(!dialog.key(key(KeyCode::Enter), &keys, &tmux));
        dialog.paste("ignored");
        assert!(dialog.name.is_empty());
        assert!(dialog.receiver.is_none());
        assert!(dialog.key(key(KeyCode::Esc), &keys, &tmux));
    }

    #[test]
    fn configured_controls_navigate_and_review_without_dispatch() {
        let keys: Keys = toml::from_str(
            "confirm = ['F7']\nnext_project = ['F8']\nprevious_project = ['F9']\ncancel = ['F10']",
        )
        .unwrap();
        let tmux = Tmux {
            socket: "/unused".into(),
        };
        let mut dialog = Dialog::new("/".into());
        dialog.paste("session");
        dialog.key(key(KeyCode::F(8)), &keys, &tmux);
        assert_eq!(dialog.field, 1);
        dialog.key(key(KeyCode::F(9)), &keys, &tmux);
        assert_eq!(dialog.field, 0);
        dialog.key(key(KeyCode::F(7)), &keys, &tmux);
        assert!(dialog.confirming);
        dialog.key(key(KeyCode::F(8)), &keys, &tmux);
        assert!(!dialog.confirming);
        assert!(dialog.key(key(KeyCode::F(10)), &keys, &tmux));
        assert!(!dialog.dispatched);
    }
}
