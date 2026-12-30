//! The menu @ opens above the box: a bar of projects over the rows of the one
//! chosen, as the kit orders and narrows them (`mention_menu`). ↑ ↓ highlight
//! a row, Tab or Enter takes it, Shift+Tab and Shift+← → choose a project.

use super::{Composer, ComposerAction, Mention};
use crate::chat::markdown::dim;
use crate::dialog::{BLUE, FG, MUTED, SURFACE};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use unicode_width::UnicodeWidthStr;
use vendetta_kit::mention_menu::{self, MentionProject};
use vendetta_ui_common::team::head;

/// The most rows it shows at once.
const ROWS: usize = 10;

/// The menu as it shows.
#[derive(Clone, Debug, Default)]
pub(crate) struct MentionMenu {
    pub projects: Vec<MentionProject>,
    /// The project chosen in the bar, by ID.
    pub chosen: String,
    pub rows: Vec<MentionRow>,
    /// The @ is followed by a sentence that names nothing: no menu shows.
    pub over: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MentionRow {
    Named {
        mention: Mention,
        /// An agent's state, as the chat list draws it.
        glyph: Option<(&'static str, Color)>,
        /// Since when it was last active: "5m", "ended 2d".
        age: String,
    },
    /// So many older and ended chats, which it opens in place.
    Older(u32),
    /// So many matches in other projects, which it lists.
    Elsewhere(u32),
}

impl MentionRow {
    /// Whether it is the row `other` was, wherever it now stands.
    fn is(&self, other: &MentionRow) -> bool {
        match (self, other) {
            (MentionRow::Named { mention: a, .. }, MentionRow::Named { mention: b, .. }) => {
                a.kind == b.kind && a.id == b.id
            }
            (MentionRow::Older(_), MentionRow::Older(_))
            | (MentionRow::Elsewhere(_), MentionRow::Elsewhere(_)) => true,
            _ => false,
        }
    }
}

impl MentionMenu {
    /// The bar shows once there is more than one project to choose.
    fn bar(&self) -> bool {
        self.projects.len() > 2
    }

    /// The project `step` chips on from `chosen`, round the bar's ends.
    fn beside(&self, chosen: &str, step: isize) -> String {
        let at = self.projects.iter().position(|p| p.id == chosen);
        let count = self.projects.len() as isize;
        let next = (at.unwrap_or(0) as isize + step).rem_euclid(count);
        self.projects[next as usize].id.clone()
    }
}

/// What the owner opened in the menu; gone once it closes.
#[derive(Clone, Debug, Default)]
pub(crate) struct MentionChoice {
    /// The project chosen in the bar; none is where it starts.
    pub project: Option<String>,
    /// Its older and ended chats show.
    pub older: bool,
}

impl Composer {
    pub(crate) fn mention_choice(&self) -> MentionChoice {
        self.mention_choice.borrow().clone()
    }

    /// Whether the @ menu shows above the box.
    pub(crate) fn mention_open(&self) -> bool {
        self.mention_query().is_some() && !self.mention_menu.borrow().over
    }

    /// Whether the @ menu has projects to choose.
    pub(crate) fn mention_bar(&self) -> bool {
        self.mention_menu.borrow().bar()
    }

    fn choose_project(&self, project: String) {
        self.mention_choice.replace(MentionChoice {
            project: Some(project),
            older: false,
        });
        self.highlight_first();
    }

    /// The open menu's keys; `None` when the key goes on to the box.
    pub(super) fn mention_key(&mut self, event: KeyEvent) -> Option<ComposerAction> {
        if !self.mention_open() {
            return None;
        }
        let shift = event.modifiers == KeyModifiers::SHIFT;
        let plain = event.modifiers.is_empty();
        let menu = self.mention_menu.borrow().clone();
        let count = menu.rows.len();
        // The one just chosen, though it was not drawn yet.
        let chosen = self.mention_choice().project;
        let chosen = chosen.as_deref().unwrap_or(&menu.chosen);
        match event.code {
            KeyCode::Esc => self.dismissed = Some(self.text.clone()),
            KeyCode::Up | KeyCode::Down if plain && count > 0 => {
                let step = if event.code == KeyCode::Down {
                    1
                } else {
                    count - 1
                };
                let at = (self.mention_active.get() + step) % count;
                self.mention_active.set(at);
                let word = self.mention_query().map(str::to_owned);
                self.mention_moved.replace(word);
            }
            KeyCode::BackTab if menu.bar() => self.choose_project(menu.beside(chosen, 1)),
            KeyCode::Tab | KeyCode::Right if shift && menu.bar() => {
                self.choose_project(menu.beside(chosen, 1));
            }
            KeyCode::Left if shift && menu.bar() => self.choose_project(menu.beside(chosen, -1)),
            KeyCode::Tab | KeyCode::Enter if plain && count > 0 => {
                let at = self.mention_active.get().min(count - 1);
                match &menu.rows[at] {
                    MentionRow::Named { mention, .. } => {
                        return Some(self.pick_mention(mention.clone()));
                    }
                    // The first of those it opens is highlighted next.
                    MentionRow::Older(_) => self.mention_choice.borrow_mut().older = true,
                    MentionRow::Elsewhere(_) => self.choose_project(mention_menu::ALL.to_owned()),
                }
            }
            _ => return None,
        }
        Some(ComposerAction::None)
    }

    /// Once the owner has moved the highlight it stays on that row as the
    /// rows move, or on the nearest one when it is gone. Another word starts
    /// from its first row.
    fn follow_highlight(&self, rows: &[MentionRow], term: &str) {
        if self.mention_moved.borrow().as_deref() != Some(term) {
            return self.highlight_first();
        }
        let at = self.mention_active.get();
        let held = self.mention_menu.borrow().rows.get(at).cloned();
        let row = held.and_then(|held| rows.iter().position(|row| row.is(&held)));
        self.mention_active
            .set(row.unwrap_or(at.min(rows.len().saturating_sub(1))));
    }

    /// The menu above the box: its bar, the rows with the highlighted one
    /// marked, and which of how many show when more are there than fit. A
    /// word that matches nothing says so, as the apps'.
    pub(super) fn draw_mentions(&self, frame: &mut Frame, area: Rect, menu: &MentionMenu) {
        let Some(term) = self.mention_query() else {
            self.mention_menu.take();
            self.mention_choice.take();
            self.highlight_first();
            return;
        };
        self.follow_highlight(&menu.rows, term);
        self.mention_menu.replace(menu.clone());
        if menu.over || area.y == 0 {
            return;
        }
        let width = usize::from(area.width);
        let room = usize::from(area.y);
        // With room for no row beneath it, no bar.
        let bar = menu.bar() && room > 1;
        let room = room - usize::from(bar);
        let count = menu.rows.len();
        let more = count > ROWS.min(room) && room > 1;
        let shows = ROWS.min(room - usize::from(more));
        let active = self.mention_active.get();
        let first = (active + 1).saturating_sub(shows);
        let mut lines: Vec<Line<'static>> = Vec::new();
        if bar {
            lines.push(projects(menu, width));
        }
        if menu.rows.is_empty() {
            let words = match term {
                "" => "No chats or tasks to mention",
                _ => "No chat matches.",
            };
            lines.push(Line::styled(head(words, width), dim()));
        }
        let shown = menu.rows.iter().enumerate().skip(first).take(shows);
        let column = name_column(shown.clone().map(|(_, row)| row), width);
        lines.extend(shown.map(|(at, row)| row_line(row, term, at == active, column, width)));
        if more {
            let last = (first + shows).min(count);
            let words = format!("{}–{last} of {count} · ↑↓ for more", first + 1);
            lines.push(Line::styled(head(&words, width), dim()));
        }
        let height = lines.len() as u16;
        let rect = Rect::new(area.x, area.y - height, area.width, height);
        frame.render_widget(Clear, rect);
        frame.render_widget(Paragraph::new(lines), rect);
    }
}

/// The bar on one line, moved along so the chosen project shows whole.
fn projects(menu: &MentionMenu, width: usize) -> Line<'static> {
    let chips: Vec<String> = menu
        .projects
        .iter()
        .map(|project| format!(" {} ", head(&project.title, width.saturating_sub(4))))
        .collect();
    let chosen = menu.projects.iter().position(|p| p.id == menu.chosen);
    let chosen = chosen.unwrap_or(0);
    // A cut end is an arrow, a cell wide.
    let taken = |first: usize| -> usize {
        let chips = &chips[first..=chosen];
        chips.iter().map(|chip| chip.width()).sum::<usize>() + 1 + usize::from(first > 0)
    };
    let first = (0..chosen)
        .find(|&first| taken(first) <= width)
        .unwrap_or(chosen);
    let mut spans = Vec::new();
    let mut used = 0;
    if first > 0 {
        spans.push(Span::styled("‹", dim()));
        used = 1;
    }
    for (at, chip) in chips.iter().enumerate().skip(first) {
        let last = at + 1 == chips.len();
        if used + chip.width() + usize::from(!last) > width {
            spans.push(Span::styled("›", dim()));
            break;
        }
        used += chip.width();
        let style = if at == chosen {
            let style = Style::default().bg(SURFACE).fg(FG);
            style.add_modifier(Modifier::BOLD)
        } else {
            dim()
        };
        spans.push(Span::styled(chip.clone(), style));
    }
    Line::from(spans)
}

/// How wide `rows` draw their names: the longest, giving way in a line too
/// narrow for all so the details still tell two alike apart.
fn name_column<'a>(rows: impl Iterator<Item = &'a MentionRow>, width: usize) -> usize {
    let (mut names, mut details, mut ages) = (0, 0, 0);
    for row in rows {
        if let MentionRow::Named { mention, age, .. } = row {
            names = names.max(mention.name.width());
            details = details.max(mention.details.join(" · ").width());
            ages = ages.max(age.width());
        }
    }
    let room = width.saturating_sub(2 + ages + 2);
    names.min((room * 3 / 5).max(room.saturating_sub(details + 2)))
}

/// A row: its state, name, details and age.
fn row_line(row: &MentionRow, term: &str, on: bool, column: usize, width: usize) -> Line<'static> {
    let base = match on {
        true => Style::default().bg(SURFACE).fg(FG),
        false => Style::default().fg(FG),
    };
    let quiet = base.fg(MUTED);
    let mut spans = Vec::new();
    match row {
        MentionRow::Older(count) => {
            let words = format!("› {count} older and ended");
            spans.push(Span::styled(head(&words, width), quiet));
        }
        MentionRow::Elsewhere(count) => {
            let words = format!("› {count} more in All");
            spans.push(Span::styled(head(&words, width), quiet));
        }
        MentionRow::Named {
            mention,
            glyph,
            age,
        } => {
            let (glyph, color) = glyph.unwrap_or(("", MUTED));
            let pad = 2usize.saturating_sub(glyph.width());
            spans.push(Span::styled(
                format!("{glyph}{}", " ".repeat(pad)),
                base.fg(color),
            ));
            let end = if age.is_empty() { 0 } else { age.width() + 2 };
            let room = width.saturating_sub(glyph.width() + pad + end);
            let details = mention.details.join(" · ");
            let most = if details.is_empty() { room } else { column };
            let name = head(&mention.name, most);
            let gap = column.saturating_sub(name.width()) + 2;
            let left = room.saturating_sub(name.width() + gap);
            spans.extend(marked(&name, term, base));
            if left > 4 && !details.is_empty() {
                spans.push(Span::styled(" ".repeat(gap), base));
                spans.extend(marked(&head(&details, left), term, quiet));
            }
            let used: usize = spans.iter().map(|s| s.content.width()).sum();
            let pad = width.saturating_sub(used + age.width());
            spans.push(Span::styled(" ".repeat(pad), base));
            spans.push(Span::styled(age.clone(), quiet));
        }
    }
    let used: usize = spans.iter().map(|s| s.content.width()).sum();
    spans.push(Span::styled(" ".repeat(width.saturating_sub(used)), base));
    Line::from(spans)
}

/// `text` with the typed words marked.
fn marked(text: &str, term: &str, base: Style) -> Vec<Span<'static>> {
    let marks = mention_menu::marks(text, term);
    let units: Vec<u16> = text.encode_utf16().collect();
    let part = |from: u32, to: u32| String::from_utf16_lossy(&units[from as usize..to as usize]);
    let mut spans = Vec::new();
    let mut from = 0;
    for &[start, end] in marks.as_chunks::<2>().0 {
        let hit = base.add_modifier(Modifier::BOLD).fg(BLUE);
        spans.push(Span::styled(part(from, start), base));
        spans.push(Span::styled(part(start, end), hit));
        from = end;
    }
    spans.push(Span::styled(part(from, units.len() as u32), base));
    spans.retain(|span| !span.content.is_empty());
    spans
}
