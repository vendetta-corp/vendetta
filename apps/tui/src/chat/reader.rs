//! "Read in full": one message's Markdown as sent, over the whole view, with
//! nothing beside it. The chooser lets go of the mouse while it shows, so the
//! terminal's own selection copies its text as it reads.
use super::markdown::wrap;
use crate::dialog::{FG, MUTED};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

pub(crate) struct Reader {
    pub title: String,
    pub text: String,
    /// Lines down from the top.
    scroll: usize,
    /// The lines and height last drawn, for paging.
    total: usize,
    height: usize,
}

/// What a key did to the reader.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Read {
    Stay,
    Close,
    Copy,
}

impl Reader {
    pub(crate) fn new(title: String, text: String) -> Self {
        Reader {
            title,
            text,
            scroll: 0,
            total: 0,
            height: 1,
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> Read {
        let page = self.height.saturating_sub(1).max(1) as isize;
        let by: isize = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Read::Close,
            KeyCode::Char('C') | KeyCode::Char('c') => return Read::Copy,
            KeyCode::Down | KeyCode::Char('j') => 1,
            KeyCode::Up | KeyCode::Char('k') => -1,
            KeyCode::PageDown | KeyCode::Char(' ') => page,
            KeyCode::PageUp => -page,
            KeyCode::Home => isize::MIN / 2,
            KeyCode::End => isize::MAX / 2,
            _ => 0,
        };
        let most = self.total.saturating_sub(self.height);
        self.scroll = ((self.scroll as isize).saturating_add(by).max(0) as usize).min(most);
        Read::Stay
    }

    pub(crate) fn draw(&mut self, frame: &mut Frame, area: Rect) {
        frame.render_widget(Clear, area);
        if area.height < 3 {
            return;
        }
        let width = usize::from(area.width).max(8);
        let lines: Vec<Line<'static>> = self
            .text
            .lines()
            .flat_map(|line| {
                let wrapped = wrap(&[Span::raw(line.to_owned())], width, Vec::new(), Vec::new());
                if wrapped.is_empty() {
                    vec![Line::default()]
                } else {
                    wrapped
                }
            })
            .collect();
        self.height = usize::from(area.height) - 2;
        self.total = lines.len();
        self.scroll = self.scroll.min(self.total.saturating_sub(self.height));
        let head = Rect { height: 1, ..area };
        frame.render_widget(
            Paragraph::new(Line::styled(
                self.title.clone(),
                Style::default().fg(FG).add_modifier(Modifier::BOLD),
            )),
            head,
        );
        let body = Rect {
            y: area.y + 1,
            height: area.height - 2,
            ..area
        };
        let shown: Vec<Line<'static>> = lines
            .into_iter()
            .skip(self.scroll)
            .take(self.height)
            .collect();
        frame.render_widget(Paragraph::new(shown).style(Style::default().fg(FG)), body);
        let foot = Rect {
            y: area.y + area.height - 1,
            height: 1,
            ..area
        };
        let place = if self.total > self.height {
            format!(
                "{}–{} of {} · ",
                self.scroll + 1,
                (self.scroll + self.height).min(self.total),
                self.total
            )
        } else {
            String::new()
        };
        frame.render_widget(
            Paragraph::new(Line::styled(
                format!("{place}Select with the mouse · C copy all · ↑↓ PgUp PgDn · Esc close"),
                Style::default().fg(MUTED),
            )),
            foot,
        );
    }
}
