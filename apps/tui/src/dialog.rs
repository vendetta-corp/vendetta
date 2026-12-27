//! The chooser's shared modal look: a centered frame, labeled fields, action
//! menus, and key hints. Screens keep their own state and key handling.
use crate::keys::{Action, Keys};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Clear, Paragraph, Wrap},
};

// The chooser's theme: ink and state tones as the shared minimal style
// defines them (spec section 0). Every colour the chooser draws comes from here.
pub const BG: Color = Color::Rgb(23, 23, 25);
/// Primary ink.
pub const FG: Color = Color::Rgb(217, 217, 220);
/// Secondary ink.
pub const SECONDARY: Color = Color::Rgb(163, 163, 167);
pub const MUTED: Color = Color::Rgb(118, 118, 122);
/// The faintest ink: section labels, a project name beside a title.
pub const FAINT: Color = Color::Rgb(88, 88, 92);
/// The one faint fill step: the selection, across the full row.
pub const SURFACE: Color = Color::Rgb(44, 44, 48);
/// A primary button's fill: one step stronger than a plain one, never inverted.
pub const STRONG: Color = Color::Rgb(54, 54, 58);
/// A focused button's fill, a step past a primary one.
pub const FOCUS: Color = Color::Rgb(66, 66, 70);
/// A modal or overlay's fill, a step off `BG`.
pub const RAISED: Color = Color::Rgb(35, 35, 38);
/// Ready, and the keys that are acted on.
pub const BLUE: Color = Color::Rgb(134, 166, 198);
/// Running.
pub const GREEN: Color = Color::Rgb(111, 174, 134);
/// A question.
pub const YELLOW: Color = Color::Rgb(196, 171, 106);
/// An approval, and what went wrong.
pub const RED: Color = Color::Rgb(197, 134, 118);
/// At a usage limit, pinned.
pub const PEACH: Color = Color::Rgb(190, 152, 112);
pub const MAUVE: Color = Color::Rgb(150, 140, 170);
/// Section titles: help's, and the By state groups'.
pub const SECTION: Color = FAINT;
/// Teams, kept, sandboxes and shares: marks with a meaning of their own, kept quiet.
pub const MANAGER: Color = Color::Rgb(190, 160, 185);
pub const MEMBER: Color = Color::Rgb(150, 130, 145);
pub const SANDBOX: Color = Color::Rgb(120, 170, 180);
pub const KEPT: Color = Color::Rgb(120, 170, 190);
/// Diff fills: the add and remove tones at 8% over `BG`.
pub const ADD_BG: Color = Color::Rgb(30, 35, 34);
pub const DEL_BG: Color = Color::Rgb(37, 32, 32);
pub const PICKED_BG: Color = Color::Rgb(40, 44, 56);

/// A frame-less border: its rows stay blank, so a title or spacing is all that
/// sets a panel apart.
pub const BLANK: ratatui::symbols::border::Set = ratatui::symbols::border::Set {
    top_left: " ",
    top_right: " ",
    bottom_left: " ",
    bottom_right: " ",
    vertical_left: " ",
    vertical_right: " ",
    horizontal_top: " ",
    horizontal_bottom: " ",
};

/// A panel with no frame: a faint title line, in normal ink while it has the keys.
pub fn quiet<'a>(active: bool) -> Block<'a> {
    Block::default()
        .borders(Borders::TOP)
        .border_set(BLANK)
        .title_style(Style::default().fg(if active { SECONDARY } else { FAINT }))
}

/// [`quiet`], with a column of space at each side unless `compact`: the gap
/// between panels beside one another.
pub fn quiet_panel<'a>(active: bool, compact: bool) -> Block<'a> {
    quiet(active).padding(ratatui::widgets::Padding::horizontal(u16::from(!compact)))
}

/// A box with no outline: a faint fill and a muted title, the geometry a
/// bordered one had.
pub fn plain_box<'a>(title: Line<'a>) -> Block<'a> {
    Block::bordered()
        .border_set(BLANK)
        .style(Style::default().bg(BG))
        .title(title)
}

/// What a modal or overlay does to the screen: everything behind it drops to
/// the faint tone, and `rect` is cleared for the modal's own fill.
pub fn scrim(frame: &mut Frame, rect: Rect) {
    let area = frame.area();
    let buffer = frame.buffer_mut();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = &mut buffer[(x, y)];
            cell.fg = FAINT;
            cell.modifier = Modifier::empty();
        }
    }
    frame.render_widget(Clear, rect);
}

/// Draws a modal of at most `width` × `height` centered in the screen
/// and returns its padded inner area. Small terminals get the whole screen.
pub fn modal(frame: &mut Frame, title: &str, width: u16, height: u16) -> Rect {
    modal_colored(frame, title, width, height, SECONDARY)
}

/// A modal whose frame and title use `color`, such as red for destructive questions.
pub fn modal_colored(
    frame: &mut Frame,
    title: &str,
    width: u16,
    height: u16,
    color: Color,
) -> Rect {
    let area = frame.area();
    let width = width.min(area.width);
    let height = height.min(area.height);
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    // A modal that fills the screen is a page: its own ground, nothing to dim.
    let page = rect == area;
    if page {
        frame.render_widget(Clear, rect);
    } else {
        scrim(frame, rect);
    }
    let block = Block::default()
        .borders(Borders::TOP | Borders::BOTTOM)
        .border_set(BLANK)
        .title(Line::styled(
            format!(" {title} "),
            Style::default().fg(color),
        ))
        .style(Style::default().bg(if page { BG } else { RAISED }).fg(FG));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    let pad = padding(inner.width);
    Rect::new(inner.x + pad, inner.y, inner.width - 2 * pad, inner.height)
}

/// The empty columns at each side of a modal this wide: one when there is room for it.
fn padding(width: u16) -> u16 {
    (width > 20).into()
}

/// A modal's width: up to `max`, with a margin only where there is room for one.
pub fn width_for(screen: u16, max: u16) -> u16 {
    if screen < 44 {
        screen
    } else {
        screen.saturating_sub(4).min(max)
    }
}

/// The terminal columns `text` occupies.
pub fn width(text: &str) -> usize {
    Span::raw(text).width()
}

/// The longest suffix of `text` that fits in `columns`, so a cursor stays visible.
pub fn tail(text: &str, columns: usize) -> &str {
    let mut used = 0;
    let mut start = text.len();
    let mut bytes = [0; 4];
    for (index, character) in text.char_indices().rev() {
        let w = width(character.encode_utf8(&mut bytes));
        if used + w > columns {
            break;
        }
        used += w;
        start = index;
    }
    &text[start..]
}

/// `text` cut to `columns`, ending in an ellipsis when shortened.
pub fn head(text: &str, columns: usize) -> String {
    if width(text) <= columns {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    let mut bytes = [0; 4];
    for character in text.chars() {
        let w = width(character.encode_utf8(&mut bytes));
        if used + w + 1 > columns {
            break;
        }
        used += w;
        out.push(character);
    }
    out.push('…');
    out
}

/// A path in `columns`: the home folder as `~`, and when still too wide, its
/// end, which names the place.
pub fn short_path(path: &str, columns: usize) -> String {
    let home = std::env::var("HOME").ok().and_then(|home| {
        path.strip_prefix(&home)
            .filter(|rest| rest.is_empty() || rest.starts_with('/'))
            .map(|rest| format!("~{rest}"))
    });
    let path = home.as_deref().unwrap_or(path);
    if width(path) <= columns {
        return path.to_owned();
    }
    format!("…{}", tail(path, columns.saturating_sub(1)))
}

/// An agent's folder and branch in `columns`, as `CWD · BRANCH`: the home
/// folder as `~`; when too wide, the folder loses whole leading folders, then
/// goes; the branch is never cut, and is left out only when alone it does not fit.
pub fn folder_branch(cwd: &str, branch: &str, columns: usize) -> String {
    let folder = if cwd.is_empty() {
        String::new()
    } else {
        short_path(cwd, usize::MAX)
    };
    let full = match (folder.is_empty(), branch.is_empty()) {
        (true, true) => return String::new(),
        (false, true) => folder.clone(),
        (true, false) => branch.to_owned(),
        (false, false) => format!("{folder} · {branch}"),
    };
    if width(&full) <= columns {
        return full;
    }
    let after = if branch.is_empty() {
        String::new()
    } else {
        format!(" · {branch}")
    };
    let room = columns.saturating_sub(width(&after));
    // Whole folders from the end, the last always, after an ellipsis.
    let mut kept = String::new();
    for part in folder.rsplit('/').filter(|part| !part.is_empty()) {
        let next = if kept.is_empty() {
            part.to_owned()
        } else {
            format!("{part}/{kept}")
        };
        if width(&next) + 2 > room {
            break;
        }
        kept = next;
    }
    if !kept.is_empty() {
        return format!("…/{kept}{after}");
    }
    if !branch.is_empty() && width(branch) <= columns {
        return branch.to_owned();
    }
    String::new()
}

/// Newlines and tabs shown literally on one line.
pub fn one_line(value: &str) -> std::borrow::Cow<'_, str> {
    if !value.contains(['\n', '\t']) {
        return value.into();
    }
    value.replace('\n', "⏎ ").replace('\t', "  ").into()
}

pub enum Value<'a> {
    /// Free text; focused text shows a cursor.
    Text(&'a str),
    /// One of several options changed with Left/Right.
    Choice(&'a str),
    /// Shown but not editable here.
    Fixed(&'a str),
}

pub struct Field<'a> {
    pub label: &'a str,
    pub value: Value<'a>,
    /// A path: shown by its end, which names the place, when too wide.
    pub path: bool,
    /// Shown muted while the text is empty, focused or not.
    pub hint: &'a str,
    /// Grayed: a choice that cannot be taken, such as one placement denies.
    pub muted: bool,
}

impl<'a> Field<'a> {
    pub fn text(label: &'a str, value: &'a str) -> Self {
        Self {
            label,
            value: Value::Text(value),
            path: false,
            hint: "",
            muted: false,
        }
    }
    pub fn choice(label: &'a str, value: &'a str) -> Self {
        Self {
            label,
            value: Value::Choice(value),
            path: false,
            hint: "",
            muted: false,
        }
    }
    pub fn fixed(label: &'a str, value: &'a str) -> Self {
        Self {
            label,
            value: Value::Fixed(value),
            path: false,
            hint: "",
            muted: false,
        }
    }
    pub fn hint(self, hint: &'a str) -> Self {
        Self { hint, ..self }
    }
    pub fn path(self) -> Self {
        Self { path: true, ..self }
    }
    pub fn muted(self, muted: bool) -> Self {
        Self { muted, ..self }
    }
}

/// One line per field: a right-aligned label column and its value. The focused
/// field is highlighted; `editing` false shows it without a cursor, as in review.
pub fn fields(
    fields: &[Field],
    focused: Option<usize>,
    editing: bool,
    columns: u16,
) -> Vec<Line<'static>> {
    let label_width = fields.iter().map(|f| width(f.label)).max().unwrap_or(0);
    let available = usize::from(columns).saturating_sub(label_width + 3);
    fields
        .iter()
        .enumerate()
        .map(|(index, field)| {
            let active = focused == Some(index);
            let label = Span::styled(
                format!("{:>label_width$}  ", field.label),
                if active {
                    Style::default().fg(BLUE)
                } else {
                    Style::default().fg(MUTED)
                },
            );
            let marker = Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE));
            let value = match field.value {
                Value::Text(text) if active && editing => {
                    let shown = one_line(text);
                    vec![
                        Span::styled(
                            tail(&shown, available.saturating_sub(1)).to_owned(),
                            Style::default().fg(FG),
                        ),
                        Span::styled("▏", Style::default().fg(BLUE)),
                        Span::styled(
                            if text.is_empty() {
                                head(field.hint, available.saturating_sub(1))
                            } else {
                                String::new()
                            },
                            Style::default().fg(MUTED),
                        ),
                    ]
                }
                Value::Text("") => vec![Span::styled(
                    head(field.hint, available),
                    Style::default().fg(MUTED),
                )],
                Value::Text(text) | Value::Fixed(text) => vec![Span::styled(
                    if field.path {
                        short_path(&one_line(text), available)
                    } else {
                        head(&one_line(text), available)
                    },
                    Style::default().fg(if field.muted || matches!(field.value, Value::Fixed(_)) {
                        MUTED
                    } else {
                        FG
                    }),
                )],
                Value::Choice(text) if active && editing => vec![
                    Span::styled("‹ ", Style::default().fg(BLUE)),
                    Span::styled(
                        head(text, available.saturating_sub(4)),
                        Style::default().fg(if field.muted { MUTED } else { FG }),
                    ),
                    Span::styled(" ›", Style::default().fg(BLUE)),
                ],
                Value::Choice(text) => vec![Span::styled(
                    head(text, available),
                    Style::default().fg(if field.muted { MUTED } else { FG }),
                )],
            };
            let mut spans = vec![marker, label];
            spans.extend(value);
            let line = Line::from(spans);
            if active {
                line.style(Style::default().bg(SURFACE))
            } else {
                line
            }
        })
        .collect()
}

/// Key hints such as `Enter save  Esc cancel`, keys emphasized.
pub fn hints(items: &[(String, &str)]) -> Line<'static> {
    let mut spans = Vec::new();
    for (key, label) in items.iter().filter(|(key, _)| !key.is_empty()) {
        if !spans.is_empty() {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(key.clone(), Style::default().fg(SECONDARY)));
        spans.push(Span::styled(
            format!("{NBSP}{}", label.replace(' ', NBSP)),
            Style::default().fg(MUTED),
        ));
    }
    Line::from(spans)
}

/// Wrapping never parts a key from its label.
const NBSP: &str = "\u{a0}";

/// Pasted text for a one-line field: its lines joined by spaces, as typing
/// them would give, with no control characters left to hide in it.
/// Terminals often paste line breaks as carriage returns.
pub fn pasted_line(text: &str) -> String {
    text.split(['\r', '\n'])
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Key hints as plain text, each key with its label, kept together when the
/// line wraps.
pub fn hint_text<'a>(items: impl IntoIterator<Item = (String, &'a str)>) -> String {
    items
        .into_iter()
        .filter(|(key, _)| !key.is_empty())
        .map(|(key, label)| format!("{key} {label}").replace(' ', NBSP))
        .collect::<Vec<_>>()
        .join("  ")
}

/// Hints for configured actions.
pub fn action_hints(keys: &Keys, items: &[(Action, &str)]) -> Line<'static> {
    hints(
        &items
            .iter()
            .map(|(action, label)| (keys.label(*action), *label))
            .collect::<Vec<_>>(),
    )
}

pub enum Tone {
    Info,
    Good,
    Warn,
    Bad,
}

/// A wrapped status message in its tone's color.
pub fn status(text: &str, tone: Tone) -> Paragraph<'static> {
    let color = match tone {
        Tone::Info => MUTED,
        Tone::Good => GREEN,
        Tone::Warn => YELLOW,
        Tone::Bad => RED,
    };
    Paragraph::new(text.to_owned())
        .style(Style::default().fg(color))
        .wrap(Wrap { trim: false })
}

/// A section heading such as `── When ──`.
/// A screen's keys over it, for `?`: each key, right-aligned, beside what it
/// does, then `note` muted.
pub fn keys_overlay(frame: &mut Frame, title: &str, rows: &[(String, String)], note: &str) {
    let width = rows
        .iter()
        .map(|(key, _)| width(key))
        .max()
        .unwrap_or_default();
    let mut lines: Vec<Line> = rows
        .iter()
        .map(|(key, description)| {
            Line::from(vec![
                Span::styled(format!("{key:>width$}  "), Style::default().fg(BLUE)),
                Span::styled(description.clone(), Style::default().fg(FG)),
            ])
        })
        .collect();
    if !note.is_empty() {
        lines.push(Line::default());
        lines.push(Line::styled(note.to_owned(), Style::default().fg(MUTED)));
    }
    let screen = frame.area();
    let inner = modal(
        frame,
        title,
        width_for(screen.width, 110),
        (lines.len() as u16 + 5).min(screen.height),
    );
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

pub fn heading(text: &str) -> Line<'static> {
    Line::from(vec![Span::styled(
        text.to_uppercase(),
        Style::default().fg(MAUVE),
    )])
}

/// A label/value line for details panes.
pub fn fact(label: &str, label_width: usize, value: impl Into<Line<'static>>) -> Line<'static> {
    let mut spans = vec![Span::styled(
        format!("{label:<label_width$}  "),
        Style::default().fg(MUTED),
    )];
    spans.extend(value.into().spans);
    Line::from(spans)
}

/// An action in a menu, picked by moving and confirming or by its letter.
#[derive(Clone)]
pub struct Item<T> {
    pub key: char,
    pub label: String,
    pub value: T,
    pub danger: bool,
    pub checked: bool,
}

impl<T> Item<T> {
    pub fn new(key: char, label: impl Into<String>, value: T) -> Self {
        Self {
            key,
            label: label.into(),
            value,
            danger: false,
            checked: false,
        }
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
}

pub struct Menu<T> {
    pub title: String,
    pub items: Vec<Item<T>>,
    pub selected: usize,
}

pub enum Pick<T> {
    None,
    Chosen(T),
    Closed,
}

impl<T: Clone> Menu<T> {
    pub fn new(title: impl Into<String>, items: Vec<Item<T>>) -> Self {
        Self {
            title: title.into(),
            items,
            selected: 0,
        }
    }

    /// Navigation goes through configured keys first; any other plain letter
    /// picks the item it labels.
    pub fn key(&mut self, key: KeyEvent, keys: &Keys) -> Pick<T> {
        let count = self.items.len();
        if count == 0 {
            return Pick::Closed;
        }
        match keys.action(key) {
            Some(Action::Down | Action::NextProject) => self.selected = (self.selected + 1) % count,
            Some(Action::Up | Action::PreviousProject) => {
                self.selected = (self.selected + count - 1) % count
            }
            Some(Action::First) => self.selected = 0,
            Some(Action::Last) => self.selected = count - 1,
            Some(Action::Confirm | Action::Expand) => {
                return Pick::Chosen(self.items[self.selected].value.clone());
            }
            Some(Action::Cancel | Action::Collapse | Action::Quit | Action::Abort) => {
                return Pick::Closed;
            }
            _ => {
                if let KeyCode::Char(c) = key.code
                    && crate::keys::plain(&key)
                    && let Some(item) = self.items.iter().find(|item| item.key == c)
                {
                    return Pick::Chosen(item.value.clone());
                }
            }
        }
        Pick::None
    }

    /// Draws the menu as a small modal centered over the screen.
    pub fn draw(&self, frame: &mut Frame, keys: &Keys) {
        let label_width = self
            .items
            .iter()
            .map(|i| width(&i.label))
            .max()
            .unwrap_or(0);
        let width = (label_width as u16 + 12)
            .max(width(&self.title) as u16 + 6)
            .max(30);
        let height = self.items.len() as u16 + 4;
        let inner = modal(frame, &self.title, width, height);
        let lines: Vec<Line> = self
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let active = index == self.selected;
                let color = if item.danger { RED } else { FG };
                let line = Line::from(vec![
                    Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE)),
                    Span::styled(format!("{} ", item.key), Style::default().fg(BLUE)),
                    Span::styled(
                        if item.checked { "● " } else { "  " },
                        Style::default().fg(GREEN),
                    ),
                    Span::styled(item.label.clone(), Style::default().fg(color)),
                ]);
                if active {
                    line.style(Style::default().bg(SURFACE))
                } else {
                    line
                }
            })
            .collect();
        let areas = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
        frame.render_widget(Paragraph::new(lines), areas[0]);
        frame.render_widget(
            Paragraph::new(action_hints(
                keys,
                &[(Action::Confirm, "choose"), (Action::Cancel, "back")],
            )),
            areas[1],
        );
    }
}

/// A yes/no question with its consequences, confirmed with the configured key.
pub fn confirm(frame: &mut Frame, keys: &Keys, title: &str, text: &str, scroll: u16) {
    let text = |_| Text::raw(text.to_owned());
    reading(frame, title, text, scroll, |ends| {
        let mut hints = vec![(Action::Confirm, "confirm"), (Action::Cancel, "back")];
        if !ends {
            hints.insert(0, (Action::Down, "more"));
        }
        action_hints(keys, &hints)
    });
}

/// A question over `text`, drawn for the columns it has and `scroll` rows down,
/// and its keys, told whether the text's end shows: how far it scrolls, and the
/// rows of it that show.
pub fn reading(
    frame: &mut Frame,
    title: &str,
    text: impl FnOnce(usize) -> Text<'static>,
    scroll: u16,
    keys: impl FnOnce(bool) -> Line<'static>,
) -> (u16, u16) {
    let screen = frame.area();
    let width = width_for(screen.width, 76);
    let columns = width.saturating_sub(2 * padding(width));
    let paragraph = Paragraph::new(text(columns.into())).wrap(Wrap { trim: false });
    let lines = paragraph.line_count(columns).min(usize::from(u16::MAX)) as u16;
    let height = lines.saturating_add(4).min(screen.height);
    let inner = modal(frame, title, width, height);
    let areas = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
    let max = lines.saturating_sub(areas[0].height);
    frame.render_widget(
        paragraph
            .style(Style::default().fg(FG))
            .scroll((scroll.min(max), 0)),
        areas[0],
    );
    frame.render_widget(Paragraph::new(keys(scroll >= max)), areas[1]);
    (max, areas[0].height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    #[test]
    fn pasted_lines_join_into_one() {
        assert_eq!(pasted_line("new\nname\n"), "new name");
        assert_eq!(pasted_line("a\r\nb\tc"), "a b c");
        assert_eq!(pasted_line("plain"), "plain");
        assert_eq!(pasted_line("pasted\rproject\r"), "pasted project");
    }

    #[test]
    fn a_modal_dims_everything_behind_it_and_fills_its_own_rect_a_step_lighter() {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 20)).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                frame.render_widget(
                    Paragraph::new("behind").style(Style::default().fg(FG).bold()),
                    area,
                );
                modal(frame, "Edit", 30, 8);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let outside = &buffer[(0, 0)];
        assert_eq!((outside.fg, outside.bg), (FAINT, Color::Reset));
        assert!(!outside.modifier.contains(Modifier::BOLD));
        // The modal's whole rect, its padding rows and columns included.
        for (x, y) in [(15, 6), (44, 6), (15, 13), (44, 13), (30, 10)] {
            assert_eq!(buffer[(x, y)].bg, RAISED, "{x},{y}");
        }
        assert_eq!(buffer[(14, 10)].bg, Color::Reset);
    }

    #[test]
    fn a_long_path_keeps_its_end() {
        assert_eq!(short_path("/srv/x", 12), "/srv/x");
        assert_eq!(
            short_path("/srv/a/very/long/path/to/project", 12),
            "…/to/project"
        );
        let home = std::env::var("HOME").unwrap();
        assert_eq!(
            short_path(&format!("{home}/projects/x"), 40),
            "~/projects/x"
        );
        assert_eq!(short_path(&format!("{home}x/y"), 80), format!("{home}x/y"));
    }

    #[test]
    fn a_folder_and_branch_cut_the_folder_first_and_never_the_branch() {
        let home = std::env::var("HOME").unwrap();
        let cwd = format!("{home}/projects/vendetta-wt/coord-proxies2");
        let full = "~/projects/vendetta-wt/coord-proxies2 · coord-proxies2";
        assert_eq!(folder_branch(&cwd, "coord-proxies2", 80), full);
        assert_eq!(
            folder_branch(&cwd, "coord-proxies2", width(full) - 1),
            "…/vendetta-wt/coord-proxies2 · coord-proxies2"
        );
        assert_eq!(
            folder_branch(&cwd, "coord-proxies2", 34),
            "…/coord-proxies2 · coord-proxies2"
        );
        assert_eq!(folder_branch(&cwd, "coord-proxies2", 30), "coord-proxies2");
        assert_eq!(folder_branch(&cwd, "coord-proxies2", 13), "");
        assert_eq!(
            folder_branch(&cwd, "", 80),
            "~/projects/vendetta-wt/coord-proxies2"
        );
        assert_eq!(folder_branch(&cwd, "", 20), "…/coord-proxies2");
        assert_eq!(folder_branch("", "main", 80), "main");
        assert_eq!(folder_branch("", "", 80), "");
        assert_eq!(folder_branch("/srv/x", "main", 80), "/srv/x · main");
    }

    #[test]
    fn text_fits_by_columns_and_keeps_the_cursor_end() {
        assert_eq!(tail("abcdef", 3), "def");
        assert_eq!(tail("日本語", 4), "本語");
        assert_eq!(tail("日本語", 3), "語");
        assert_eq!(head("abcdef", 4), "abc…");
        assert_eq!(head("abc", 4), "abc");
        assert_eq!(one_line("a\nb\tc"), "a⏎ b  c");
    }

    #[test]
    fn menus_pick_by_letter_unless_the_key_navigates() {
        let keys = Keys::default();
        let mut menu = Menu::new(
            "x",
            vec![Item::new('d', "Done", 1), Item::new('j', "Jump", 2)],
        );
        let press = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty());
        assert!(matches!(menu.key(press('d'), &keys), Pick::Chosen(1)));
        // `j` moves down by default, so it never picks "Jump".
        assert!(matches!(menu.key(press('j'), &keys), Pick::None));
        assert_eq!(menu.selected, 1);
        assert!(matches!(
            menu.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()), &keys),
            Pick::Chosen(2)
        ));
        assert!(matches!(
            menu.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::empty()), &keys),
            Pick::Closed
        ));
    }
}
