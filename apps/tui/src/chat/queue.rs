//! The open chat's queue (`Q`), as the apps' queue dialog: what waits for
//! the end of the agent's turn, in order. ↑ ↓ select, `e` edits in place
//! (Enter keeps it, Esc not), `d` or Delete removes, `K` `J` (or Alt+↑ ↓)
//! move, `c` clears, `r` resumes a queue a refused message stopped; the
//! messages a restart dropped are queued again with `a` or let go with `x`.
use super::model::Model;
use crate::dialog::{FG, MUTED, YELLOW, heading};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use serde_json::json;
use vendetta_kit::mentions;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QueueDialog {
    pub topic: String,
    selected: usize,
    /// The selected message's text being edited, and where it was.
    editing: Option<(String, String)>,
}

/// A queued message as the owner wrote it, without its references block.
pub(crate) fn shown(text: &str) -> String {
    mentions::shown(text).map_or_else(|| text.to_owned(), |(text, _)| text)
}

impl QueueDialog {
    pub(crate) fn new(topic: &str) -> QueueDialog {
        QueueDialog {
            topic: topic.to_owned(),
            selected: 0,
            editing: None,
        }
    }

    /// Handles a key: false once the dialog closes.
    pub(crate) fn key(&mut self, key: KeyEvent, model: &mut Model) -> bool {
        let items: Vec<(String, String)> = model
            .chat
            .state
            .queues
            .get(&self.topic)
            .map(|q| {
                q.items
                    .iter()
                    .map(|i| (i.id.clone(), i.text.clone()))
                    .collect()
            })
            .unwrap_or_default();
        self.selected = self.selected.min(items.len().saturating_sub(1));
        if let Some((id, draft)) = &mut self.editing {
            match key.code {
                KeyCode::Esc => self.editing = None,
                KeyCode::Enter => {
                    let id = id.clone();
                    let edited = draft.trim().to_owned();
                    self.editing = None;
                    if let Some((_, queued)) = items.iter().find(|(i, _)| *i == id)
                        && !edited.is_empty()
                    {
                        let text = mentions::edited(queued, &edited);
                        model.change_queue(&self.topic, "edit", json!({"id": id, "text": text}));
                    }
                }
                KeyCode::Backspace => {
                    draft.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    draft.clear();
                }
                KeyCode::Char(c) if crate::keys::plain(&key) => draft.push(c),
                _ => {}
            }
            return true;
        }
        let selected = items.get(self.selected).map(|(id, _)| id.clone());
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let moved = |by: isize, this: &mut Self, model: &mut Model| {
            let Some(id) = &selected else { return };
            let to = this.selected as isize + by;
            if to < 0 || to as usize >= items.len() {
                return;
            }
            model.change_queue(&this.topic, "move", json!({"id": id, "index": to}));
            this.selected = to as usize;
        };
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'Q') => return false,
            KeyCode::Up if alt => moved(-1, self, model),
            KeyCode::Down if alt => moved(1, self, model),
            KeyCode::Char('K') => moved(-1, self, model),
            KeyCode::Char('J') => moved(1, self, model),
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = (self.selected + 1).min(items.len().saturating_sub(1));
            }
            KeyCode::Char('e') | KeyCode::Enter => {
                if let Some((id, text)) = items.get(self.selected) {
                    self.editing = Some((id.clone(), shown(text)));
                }
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if let Some(id) = selected {
                    model.change_queue(&self.topic, "remove", json!({"id": id}));
                }
            }
            KeyCode::Char('c') if !items.is_empty() => {
                model.change_queue(&self.topic, "clear", json!({}));
            }
            KeyCode::Char('r') => {
                if model
                    .chat
                    .state
                    .queues
                    .get(&self.topic)
                    .is_some_and(|q| q.paused)
                {
                    model.change_queue(&self.topic, "resume", json!({}));
                }
            }
            KeyCode::Char('a') => model.restore_dropped(&self.topic, true),
            KeyCode::Char('x') => model.restore_dropped(&self.topic, false),
            _ => {}
        }
        true
    }

    pub(crate) fn draw(&self, frame: &mut Frame, model: &Model) {
        let queue = model.chat.state.queues.get(&self.topic);
        let dropped = model
            .chat
            .state
            .dropped
            .get(&self.topic)
            .cloned()
            .unwrap_or_default();
        let items = queue.map(|q| q.items.as_slice()).unwrap_or_default();
        let mut lines: Vec<Line<'static>> = Vec::new();
        if queue.is_some_and(|q| q.paused) {
            lines.push(Line::styled(
                "A queued message was refused, so the queue stopped. r resumes it.",
                Style::default().fg(YELLOW),
            ));
        }
        if queue.is_some_and(|q| q.sending.is_some()) {
            lines.push(Line::styled(
                "A queued message is with the agent; the next waits for its turn to end.",
                Style::default().fg(MUTED),
            ));
        }
        lines.push(heading("Sent in order, each after the agent's turn ends"));
        if items.is_empty() {
            lines.push(Line::styled(
                "Nothing is waiting.",
                Style::default().fg(MUTED),
            ));
        }
        for (at, item) in items.iter().enumerate() {
            let on = at == self.selected;
            let lead = Span::styled(
                format!("{} {}. ", if on { "›" } else { " " }, at + 1),
                Style::default().fg(MUTED),
            );
            let text = match &self.editing {
                Some((id, draft)) if *id == item.id => format!("{draft}▏"),
                _ => crate::dialog::one_line(&shown(&item.text)).to_string(),
            };
            let style = if on {
                Style::default().fg(FG).bold()
            } else {
                Style::default().fg(FG)
            };
            lines.push(Line::from(vec![lead, Span::styled(text, style)]));
        }
        if !dropped.is_empty() {
            lines.push(Line::default());
            lines.push(heading(
                "Lost when Vendetta restarted. These were never sent.",
            ));
            for item in &dropped {
                lines.push(Line::styled(
                    format!("  {}", crate::dialog::one_line(&shown(&item.text))),
                    Style::default().fg(MUTED),
                ));
            }
            lines.push(Line::styled(
                "a queue them again · x discard",
                Style::default().fg(MUTED),
            ));
        }
        lines.push(Line::default());
        lines.push(Line::styled(
            if self.editing.is_some() {
                "Enter keep · Esc cancel"
            } else {
                "↑↓ select · e edit · d remove · K J move · c clear · Esc close"
            },
            Style::default().fg(MUTED),
        ));
        let height = (lines.len() as u16 + 2).min(frame.area().height);
        let inner = crate::dialog::modal(frame, "Queue", 76, height);
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
    }
}
