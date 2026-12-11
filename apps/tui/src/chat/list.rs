//! The chat list as the apps group it, through the kit's tree: the Master,
//! then each project (Chats first) with its chats, a manager's team beneath
//! it. Each chat row: its state's glyph, title, what it is doing ("Working ·
//! 3m", "Background · 2 jobs · 12m", "Usage limit"), unread count, and marks.
use super::model::Model;
use crate::ui::Shown;
use ratatui::{
    prelude::*,
    widgets::{List, ListItem, ListState},
};
use vendetta_kit::models::{AgentState, Topic};
use vendetta_kit::tree::{self, Query, TreeTopic};
use vendetta_ui_common::icons::{Icon, IconSet};

/// How the list lays its chats out (web: Tree and Projects layouts).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Layout {
    #[default]
    Tree,
    /// Projects only; a project opens to its chats.
    Projects,
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    /// A project's header, by its title.
    Section { id: String, title: String },
    /// A chat, beneath `depth` managers.
    Chat { topic: String, depth: u32 },
}

impl Row {
    pub(crate) fn topic(&self) -> Option<&str> {
        match self {
            Row::Chat { topic, .. } => Some(topic),
            Row::Section { .. } => None,
        }
    }
}

/// What the list shows.
#[derive(Clone, Debug, Default)]
pub(crate) struct Filter {
    pub query: String,
    pub layout: Layout,
    /// In the Projects layout, the project entered, by title.
    pub project: Option<String>,
}

/// The group's title as the apps show it: a shared project names its sharer.
fn group_title(group: &vendetta_app_wire::Group) -> String {
    match &group.shared_by {
        Some(by) => format!("{} · {by}", group.name),
        None => group.name.clone(),
    }
}

/// The list's rows, as the kit's tree orders them.
pub(crate) fn rows(model: &Model, filter: &Filter) -> Vec<Row> {
    let state = &model.chat.state;
    let topics: Vec<&Topic> = state.topics.values().collect();
    // Where each runs (#381), which the filter matches too.
    let places: Vec<String> = topics
        .iter()
        .map(|t| {
            vendetta_kit::place::full(
                t.worker.as_ref().map(|worker| worker.name.clone()),
                t.sandbox.as_ref().map(|sandbox| sandbox.name.clone()),
            )
            .unwrap_or_default()
        })
        .collect();
    let input: Vec<TreeTopic> = topics
        .iter()
        .zip(&places)
        .map(|(t, place)| TreeTopic {
            id: &t.id,
            title: &t.title,
            state: t.state,
            group: t.group.as_deref(),
            master: t.master,
            managers: t.managers.iter().map(String::as_str).collect(),
            activity: model.chat.activity(t),
            declared: t.declared.is_some(),
            start: t.start.is_some(),
            unread: !t.muted && model.unread(&t.id) > 0,
            place,
        })
        .collect();
    let titles: Vec<(String, String)> = state
        .groups
        .values()
        .map(|g| (g.id.clone(), group_title(g)))
        .collect();
    let groups: Vec<(&str, &str)> = titles
        .iter()
        .map(|(id, title)| (id.as_str(), title.as_str()))
        .collect();
    let project = match filter.layout {
        Layout::Projects => filter.project.as_deref(),
        Layout::Tree => None,
    };
    let built = tree::tree(
        &input,
        &groups,
        &Query {
            filter: &filter.query,
            exited: !filter.query.trim().is_empty(),
            starting: &[],
            project,
        },
    );
    let pins: Vec<&str> = model.pins.iter().map(String::as_str).collect();
    let built = tree::arrange(&built, &input, &[], &pins);
    let mut rows = Vec::new();
    if let Some(master) = built.master.filter(|_| project.is_none()) {
        rows.push(Row::Chat {
            topic: topics[master as usize].id.clone(),
            depth: 0,
        });
    }
    let projects_only = filter.layout == Layout::Projects && project.is_none();
    for section in built.sections {
        rows.push(Row::Section {
            id: section.id,
            title: section.title,
        });
        if projects_only {
            continue;
        }
        rows.extend(section.rows.iter().map(|row| Row::Chat {
            topic: topics[row.index()].id.clone(),
            depth: row.depth,
        }));
    }
    rows
}

/// The page letters the kit's keymap names, as the list's keys: 1–9, then a
/// page letter and 1–9. The terminal shows them lower-case, as it sends them.
fn pages() -> &'static [&'static str] {
    vendetta_kit::keymap::action(vendetta_kit::keymap::ActionId::ListPages).keys
}

/// The key that opens the `index`th chat row.
pub(crate) fn row_key(index: usize) -> Option<String> {
    vendetta_kit::keymap::row_key(index, pages()).map(|key| key.to_lowercase())
}

/// The chat row a key opens: a digit, or a page letter then a digit.
pub(crate) fn row_index(page: Option<char>, digit: char) -> Option<usize> {
    let key: String = page.into_iter().chain([digit]).collect();
    vendetta_kit::keymap::row_index(&key, pages())
}

/// The state the chooser draws for a chat's: its glyph and colour; none
/// for an exited one, and for one out of reach.
pub(crate) fn shown(state: Option<AgentState>) -> Option<Shown> {
    Some(match state? {
        AgentState::Running | AgentState::Starting => Shown::Running,
        AgentState::TeamWorking => Shown::TeamWorking,
        AgentState::Question => Shown::Input,
        AgentState::Approval => Shown::Approval,
        AgentState::Limited => Shown::Limited,
        AgentState::Idle => Shown::Idle,
        AgentState::Unknown => Shown::Unknown,
        AgentState::Exited => return None,
    })
}

/// What a chat's row says it is doing, in words; none when nothing.
pub(crate) fn doing(topic: &Topic, unreachable: bool, now_ms: i64) -> Option<String> {
    use vendetta_kit::words;
    if unreachable {
        return Some("Unreachable".into());
    }
    if let Some(start) = &topic.start {
        return Some(vendetta_kit::start::start_view(start, now_ms).title);
    }
    if topic.stopping_ms.is_some() {
        return Some(vendetta_kit::stop::stop_control(topic.stopping_ms, now_ms).label);
    }
    match topic.state {
        AgentState::Running => {
            if let Some(jobs) = topic.background_jobs {
                return Some(words::background(jobs, topic.background_since_ms, now_ms));
            }
            Some(
                match topic.turn_started_ms.map(|ms| words::ago(ms, now_ms)) {
                    Some(span) if !span.is_empty() && span != "now" => format!("Working · {span}"),
                    _ => "Working".into(),
                },
            )
        }
        AgentState::Limited => {
            let resets = words::limit_resets(topic.limit_resets_ms, now_ms);
            Some(if resets.is_empty() {
                "Usage limit".into()
            } else {
                format!("Usage limit · {resets}")
            })
        }
        AgentState::Question => Some("Question".into()),
        AgentState::Approval => Some("Approval".into()),
        AgentState::TeamWorking => Some("Team working".into()),
        AgentState::Unknown => topic.stale_ms.map(|ms| words::stale_for(ms, now_ms)),
        AgentState::Starting => Some("Starting…".into()),
        AgentState::Idle | AgentState::Exited => None,
    }
}

/// A chat's marks, glyph by glyph: muted, kept, ephemeral, sandbox, shared.
fn marks(topic: &Topic, icons: &IconSet) -> String {
    let mut marks = Vec::new();
    if topic.manager {
        marks.push(icons.get(Icon::Manager));
    }
    if topic.muted {
        marks.push(icons.get(Icon::Muted));
    }
    if topic.kept {
        marks.push(icons.get(Icon::Kept));
    }
    if topic.ephemeral {
        marks.push(icons.get(Icon::Ephemeral));
    }
    if topic.sandbox.is_some() {
        marks.push(icons.get(Icon::Sandbox));
    }
    if topic.shared.is_some() {
        marks.push(icons.get(Icon::Received));
    }
    if !topic.shares.is_empty() {
        marks.push(icons.get(Icon::Given));
    }
    marks.join(" ")
}

const MUTED: Color = crate::dialog::MUTED;
const FG: Color = crate::dialog::FG;
const ACCENT: Color = crate::dialog::MAUVE;
const DRAFT: Color = crate::dialog::PEACH;

/// One chat row's line, `key` its open key.
pub(crate) fn chat_line(
    model: &Model,
    topic: &Topic,
    depth: u32,
    key: Option<&str>,
    icons: &IconSet,
    now_ms: i64,
) -> Line<'static> {
    let unreachable = model.unreachable(topic).is_some();
    let state = shown(model.state_of(topic));
    let glyph = state.map_or(icons.get(Icon::Exited), |s| s.icon(icons));
    let color = crate::plugin_page::state_color(state);
    let mut spans = vec![
        Span::styled(
            format!("{:>2} ", key.unwrap_or("")),
            Style::default().fg(MUTED),
        ),
        Span::raw("  ".repeat(depth as usize)),
        Span::styled(format!("{glyph} "), Style::default().fg(color)),
        Span::styled(
            if topic.title.is_empty() {
                "Untitled".to_owned()
            } else {
                topic.title.clone()
            },
            Style::default().fg(if state.is_some() { FG } else { MUTED }),
        ),
    ];
    // A draft left in another chat says so, unless the chat waits on the owner.
    let draft = model
        .chats
        .get(&topic.id)
        .map(|ui| ui.draft.trim())
        .filter(|draft| !draft.is_empty() && model.open.as_deref() != Some(&topic.id))
        .filter(|_| {
            !matches!(
                model.state_of(topic),
                Some(AgentState::Question | AgentState::Approval)
            )
        });
    if let Some(draft) = draft {
        spans.push(Span::styled("  Draft: ", Style::default().fg(DRAFT)));
        spans.push(Span::styled(
            crate::dialog::one_line(draft).to_string(),
            Style::default().fg(MUTED),
        ));
    } else if let Some(doing) = doing(topic, unreachable, now_ms) {
        spans.push(Span::styled(
            format!("  {doing}"),
            Style::default().fg(MUTED),
        ));
    }
    let unread = model.unread(&topic.id);
    if unread > 0 {
        spans.push(Span::styled(
            format!("  {unread}"),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ));
    }
    let marks = marks(topic, icons);
    if !marks.is_empty() {
        spans.push(Span::styled(
            format!("  {marks}"),
            Style::default().fg(MUTED),
        ));
    }
    if let Some(worker) = worker_tag(model, topic, icons) {
        spans.push(Span::styled(
            format!("  {worker}"),
            Style::default().fg(MUTED),
        ));
    }
    Line::from(spans)
}

/// A chat's worker at a glance, as the apps draw its icon: the built-in
/// icon's glyph, the owner's emoji, or, where fonts lack the glyph, the
/// worker's name cut short. None off a coordinator.
pub(crate) fn worker_tag(model: &Model, topic: &Topic, icons: &IconSet) -> Option<String> {
    let icon = model.worker_icon(topic)?;
    Some(match icons.worker(&icon) {
        Some(glyph) => glyph.to_owned(),
        None => {
            let name = topic.worker.as_ref().map_or("", |w| w.name.as_str());
            let short: String = name.chars().take(WORKER_TAG).collect();
            if short.chars().count() < name.chars().count() {
                format!("{short}…")
            } else {
                short
            }
        }
    })
}

/// The most of a worker's name its tag shows where fonts lack its icon.
const WORKER_TAG: usize = 6;

/// Where the owner is in the list.
pub(crate) struct Cursor<'a> {
    /// The highlighted row.
    pub selected: usize,
    /// A page letter typed, waiting for its digit.
    pub page: Option<char>,
    /// Chats picked for Delete.
    pub picked: &'a std::collections::HashSet<String>,
    /// The keys go to the list.
    pub focused: bool,
}

/// What a row says under its title, as the apps' second line: its last
/// words; nothing while it needs the owner, whose state says it, or while its
/// line shows a draft.
fn subtitle(model: &Model, topic: &Topic) -> Option<String> {
    let state = model.state_of(topic)?;
    let draft = model
        .chats
        .get(&topic.id)
        .is_some_and(|ui| !ui.draft.trim().is_empty())
        && model.open.as_deref() != Some(&topic.id);
    if state.needs_attention() || draft {
        return None;
    }
    model
        .chat
        .row_preview(Some(&topic.id), state)
        .map(|words| first_line(&words))
        .filter(|words| !words.is_empty())
}

fn first_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `text` cut to `width` cells, with an ellipsis when cut.
fn clip(text: &str, width: usize) -> String {
    use unicode_width::UnicodeWidthChar;
    if unicode_width::UnicodeWidthStr::width(text) <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > width {
            break;
        }
        used += w;
        out.push(c);
    }
    if width > 0 {
        out.push('…');
    }
    out
}

/// A chat's row: its line, then its age at the right edge, and its last words, beneath it in `two` lines, else after it where there is room.
fn chat_item(
    mut line: Line<'static>,
    words: Option<String>,
    age: String,
    depth: u32,
    width: usize,
    two: bool,
) -> ListItem<'static> {
    let muted = Style::default().fg(MUTED);
    let words_spans = |words: &str, room: usize| -> Vec<Span<'static>> {
        let text = clip(words, room);
        if text.is_empty() {
            return Vec::new();
        }
        vec![Span::styled(text, muted)]
    };
    let age_width = if age.is_empty() { 0 } else { age.len() + 1 };
    let used = line.width();
    if !two && let Some(words) = &words {
        let room = width.saturating_sub(used + 3 + age_width);
        if room >= 8 {
            line.spans.push(Span::styled(" · ", muted));
            line.spans.extend(words_spans(words, room));
        }
    }
    let used = line.width();
    if age_width > 0 && used + age_width <= width {
        line.spans
            .push(Span::raw(" ".repeat(width - used - age.len())));
        line.spans.push(Span::styled(age, muted));
    }
    match words.filter(|_| two) {
        Some(words) => {
            let indent = 5 + 2 * depth as usize;
            let mut second = vec![Span::raw(" ".repeat(indent))];
            second.extend(words_spans(&words, width.saturating_sub(indent)));
            ListItem::new(vec![line, Line::from(second)])
        }
        None => ListItem::new(line),
    }
}

/// Draws the list in `area`.
pub(crate) fn draw(
    frame: &mut Frame,
    area: Rect,
    model: &Model,
    rows: &[Row],
    cursor: Cursor,
    icons: &IconSet,
    now_ms: i64,
) {
    let Cursor {
        selected,
        page: pending_page,
        picked,
        focused,
    } = cursor;
    let mut chat_index = 0;
    // Two lines a chat when every row fits so, as the apps' rows read.
    let chats = rows.iter().filter(|row| row.topic().is_some()).count();
    let two = usize::from(area.height) >= rows.len() + chats;
    let width = usize::from(area.width);
    let items: Vec<ListItem> = rows
        .iter()
        .map(|row| match row {
            Row::Section { title, .. } => ListItem::new(Line::from(Span::styled(
                title.clone(),
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ))),
            Row::Chat { topic, depth } => {
                let key = row_key(chat_index)
                    .filter(|key| pending_page.is_none_or(|page| key.starts_with(page)));
                chat_index += 1;
                match model.topic(topic) {
                    Some(chat) => {
                        let mut line =
                            chat_line(model, chat, *depth, key.as_deref(), icons, now_ms);
                        if picked.contains(topic) {
                            line.spans.insert(
                                1,
                                Span::styled(
                                    format!("{} ", icons.get(Icon::Tagged)),
                                    Style::default().fg(ACCENT),
                                ),
                            );
                        }
                        if model.open.as_deref() == Some(topic) {
                            line = line.style(Style::default().add_modifier(Modifier::BOLD));
                        }
                        let words = subtitle(model, chat);
                        let age = vendetta_kit::words::ago(model.chat.activity(chat), now_ms);
                        chat_item(line, words, age, *depth, width, two)
                    }
                    None => ListItem::new(""),
                }
            }
        })
        .collect();
    let mut state =
        ListState::default().with_selected(Some(crate::select::within(selected, rows.len())));
    let highlight = if focused {
        Style::default().bg(crate::dialog::SURFACE)
    } else {
        Style::default().add_modifier(Modifier::UNDERLINED)
    };
    if rows.is_empty() {
        frame.render_widget(
            ratatui::widgets::Paragraph::new(Line::styled(
                "No chats yet. n starts an agent.",
                Style::default().fg(MUTED),
            )),
            area,
        );
        return;
    }
    frame.render_stateful_widget(
        List::new(items).highlight_style(highlight),
        area,
        &mut state,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_past_the_ninth_take_a_page_letter() {
        assert_eq!(row_key(0).as_deref(), Some("1"));
        assert_eq!(row_key(8).as_deref(), Some("9"));
        assert_eq!(row_key(9).as_deref(), Some("a1"));
        assert_eq!(row_key(18).as_deref(), Some("b1"));
        assert_eq!(row_key(9 + 6 * 9), None);
        for index in 0..63 {
            let key = row_key(index).unwrap();
            let (page, digit) = match key.len() {
                1 => (None, key.chars().next().unwrap()),
                _ => (key.chars().next(), key.chars().nth(1).unwrap()),
            };
            assert_eq!(row_index(page, digit), Some(index));
        }
        assert_eq!(row_index(Some('c'), '1'), None);
        assert_eq!(row_index(None, '0'), None);
    }
}
