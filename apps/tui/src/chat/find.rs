//! Find in the open chat (`f`), as the apps' Search in chat: the messages
//! held whose text holds the words, newest first; in-between responses
//! unfolded while it is open. n goes to an older match, N a newer one.
use crate::dialog::{FG, MUTED, YELLOW};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use vendetta_kit::models::Message;

#[derive(Clone, Debug, Default)]
pub(crate) struct Find {
    pub query: String,
    /// Typing the words, before Enter.
    pub typing: bool,
    /// The matching messages' ids, oldest first.
    pub matches: Vec<String>,
    /// Which match is shown, from the newest: 0 is the newest.
    pub at: usize,
}

/// What a key did while finding.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Found {
    /// Not a find key: the chat takes it.
    Pass,
    Stay,
    /// Show the current match.
    Show,
    Close,
}

impl Find {
    pub(crate) fn new() -> Self {
        Find {
            typing: true,
            ..Find::default()
        }
    }

    /// The matches among `messages`, newest kept current.
    pub(crate) fn search(&mut self, messages: &[Message]) {
        let words = self.query.trim().to_lowercase();
        self.matches = if words.is_empty() {
            Vec::new()
        } else {
            messages
                .iter()
                .filter(|m| !m.writing && m.text.to_lowercase().contains(&words))
                .map(|m| m.id.clone())
                .collect()
        };
        self.at = self.at.min(self.matches.len().saturating_sub(1));
    }

    /// The match shown, if any.
    pub(crate) fn current(&self) -> Option<&str> {
        let index = self.matches.len().checked_sub(self.at + 1)?;
        self.matches.get(index).map(String::as_str)
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> Found {
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if self.typing {
            return match key.code {
                KeyCode::Esc => Found::Close,
                KeyCode::Enter => {
                    self.typing = false;
                    self.at = 0;
                    Found::Show
                }
                KeyCode::Backspace => {
                    self.query.pop();
                    Found::Stay
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.query.clear();
                    Found::Stay
                }
                KeyCode::Char(c) if plain => {
                    self.query.push(c);
                    Found::Stay
                }
                _ => Found::Stay,
            };
        }
        match key.code {
            KeyCode::Esc => Found::Close,
            KeyCode::Char('n') if plain => {
                if self.at + 1 < self.matches.len() {
                    self.at += 1;
                }
                Found::Show
            }
            KeyCode::Char('N') if plain => {
                self.at = self.at.saturating_sub(1);
                Found::Show
            }
            KeyCode::Char('f') if plain => {
                self.typing = true;
                Found::Stay
            }
            _ => Found::Pass,
        }
    }

    /// Its bar, over the transcript's top line.
    pub(crate) fn line(&self) -> Line<'static> {
        let mut spans = vec![
            Span::styled("Find ", Style::default().fg(MUTED)),
            Span::styled(self.query.clone(), Style::default().fg(FG)),
        ];
        if self.typing {
            spans.push(Span::styled("▏", Style::default().fg(FG)));
        }
        let count = match (self.matches.len(), self.query.trim().is_empty()) {
            (_, true) => String::new(),
            (0, false) => "  no match".into(),
            (n, false) => format!("  {} of {n}", self.at + 1),
        };
        spans.push(Span::styled(count, Style::default().fg(YELLOW)));
        let keys = if self.typing {
            "  Enter find · Esc close"
        } else {
            "  n older · N newer · f edit · Esc close"
        };
        spans.push(Span::styled(keys, Style::default().fg(MUTED)));
        Line::from(spans)
    }
}
