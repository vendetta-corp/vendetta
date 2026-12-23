//! The chat list as the server orders it and the kit's `list_view` shows it:
//! the Master, then each project (Chats first) with its chats, a manager's
//! team beneath it, each chat once. Each chat row: its state's glyph, title,
//! the kit's mark (`chat_row::look`: "Failed to start: …", "Muting…") or
//! what it is doing ("Working · 3m", "Background · 2 jobs · 12m", "Usage
//! limit"), unread count, and marks.
use super::model::Model;
use crate::ui::Shown;
use ratatui::{
    prelude::*,
    widgets::{List, ListItem, ListState},
};
use vendetta_app_wire::ListBand;
use vendetta_kit::chat_row;
use vendetta_kit::list_view::{self, ViewChat, ViewOptions};
use vendetta_kit::models::{AgentState, Topic};
use vendetta_ui_common::icons::{Icon, IconSet};

/// How the list lays its chats out.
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
    /// A chat, beneath `depth` managers, in its siblings' group `band`.
    Chat {
        topic: String,
        depth: u32,
        band: Option<ListBand>,
    },
}

impl Row {
    pub(crate) fn topic(&self) -> Option<&str> {
        match self {
            Row::Chat { topic, .. } => Some(topic),
            Row::Section { .. } => None,
        }
    }

    /// Whether `other` is this row in a list held in place: the same section,
    /// or the same chat at the same depth, whatever its band now.
    pub(crate) fn same_place(&self, other: &Row) -> bool {
        match (self, other) {
            (Row::Section { id, .. }, Row::Section { id: other, .. }) => id == other,
            (
                Row::Chat { topic, depth, .. },
                Row::Chat {
                    topic: other,
                    depth: other_depth,
                    ..
                },
            ) => topic == other && depth == other_depth,
            _ => false,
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

/// The list's rows: the server's list as given, the search and a project's
/// page derived from it (docs/app-protocol.md, Chat list).
pub(crate) fn rows(model: &Model, filter: &Filter) -> Vec<Row> {
    let state = &model.chat.state;
    let project = match filter.layout {
        Layout::Projects => filter.project.as_deref(),
        Layout::Tree => None,
    };
    // Where each runs (#381), which the search matches too.
    let read: Vec<(&Topic, String, String)> = state
        .topics
        .values()
        .map(|t| {
            let place = vendetta_kit::place::full(
                t.worker.as_ref().map(|worker| worker.name.clone()),
                t.sandbox.as_ref().map(|sandbox| sandbox.name.clone()),
                t.sandbox.as_ref().and_then(|sandbox| sandbox.host.clone()),
            )
            .unwrap_or_default();
            let group = t
                .group
                .as_ref()
                .and_then(|id| state.groups.get(id))
                .map_or("Other".to_owned(), |g| g.title());
            (t, place, group)
        })
        .collect();
    let chats: Vec<ViewChat> = read
        .iter()
        .map(|(t, place, group)| ViewChat {
            topic: &t.id,
            title: &t.title,
            place,
            project: group,
            group: t.group.as_deref(),
            exited: t.state == AgentState::Exited,
            starting: t.start.is_some(),
            muted: t.muted,
            unread: model.unread(&t.id),
        })
        .collect();
    // A project's page lists its own sections, by title.
    let entered: Option<Vec<&str>> = project.map(|project| {
        state
            .list
            .sections
            .iter()
            .filter(|s| s.title == project)
            .map(|s| s.id.as_str())
            .collect()
    });
    let searching = !filter.query.trim_matches([' ', '\t']).is_empty();
    // Every chat, exited too, each once under its manager, as the apps list them.
    let options = ViewOptions {
        query: &filter.query,
        exited: true,
        sections: entered.as_deref(),
        once: true,
        drop_empty: searching,
    };
    let list = list_view::view(&state.list, &chats, &options);
    let mut rows = Vec::new();
    if let Some(master) = list
        .master
        .as_ref()
        .and_then(|id| state.topics.get(id))
        .filter(|_| project.is_none())
    {
        rows.push(Row::Chat {
            topic: master.id.clone(),
            depth: 0,
            band: None,
        });
    }
    let projects_only = filter.layout == Layout::Projects && project.is_none();
    for section in list.sections {
        rows.push(Row::Section {
            id: section.id,
            title: section.title,
        });
        if projects_only {
            continue;
        }
        rows.extend(section.rows.into_iter().map(|row| Row::Chat {
            topic: row.topic,
            depth: row.depth,
            band: Some(row.band),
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

/// A chat's mark, as the project list has it: its state's, or its sandbox's
/// while that is down.
pub(crate) fn mark(model: &Model, topic: &Topic, icons: &IconSet) -> Span<'static> {
    let state = shown(model.state_of(topic));
    let sandbox = topic.sandbox.as_ref().filter(|_| state.is_some());
    let (icon, color) = match sandbox.and_then(|s| crate::sandboxes_ui::state_icon(s.state)) {
        Some(down) => (icons.get(down), MUTED),
        None => (
            state.map_or(icons.get(Icon::Exited), |s| s.icon(icons)),
            crate::plugin_page::state_color(state),
        ),
    };
    Span::styled(format!("{icon} "), Style::default().fg(color))
}

/// Whether a chat's sandbox, where it has one, is not running.
pub(crate) fn sandbox_down(topic: &Topic) -> bool {
    let sandbox = topic.sandbox.as_ref();
    sandbox.is_some_and(|s| crate::sandboxes_ui::state_icon(s.state).is_some())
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
        AgentState::Running | AgentState::TeamWorking if sandbox_down(topic) => None,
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

/// A chat's marks, glyph by glyph: manager, pinned, muted, kept, ephemeral,
/// sandbox, shared.
fn marks(topic: &Topic, pinned: bool, icons: &IconSet) -> String {
    let mut marks = Vec::new();
    if topic.manager {
        marks.push(icons.get(Icon::Manager));
    }
    if pinned {
        marks.push(icons.get(Icon::Pinned));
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
    // One on a host stands before its names.
    if topic.sandbox.as_ref().is_some_and(|s| s.host.is_none()) {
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
const ALARM: Color = crate::dialog::RED;

/// What a title keeps beside words the owner must read, and what those keep:
/// "  Failed to start…", then "  Failed …", as long as "  Question".
const TITLE_KEEPS: usize = 8;
const WORDS_KEEP: [usize; 2] = [18, 10];

/// One chat row's line, `key` its open key, and which of its spans is the
/// one to cut when the row is narrow: the draft, the kit's mark, or what it
/// is doing. One in a sandbox on a host names both computers in `width`, half
/// of it at least: that mark, then the title, gives way to them. The title
/// goes first where the words say that it didn't start or waits on the owner.
pub(crate) fn chat_line(
    model: &Model,
    topic: &Topic,
    depth: u32,
    key: Option<&str>,
    icons: &IconSet,
    now_ms: i64,
    width: usize,
) -> (Line<'static>, Option<usize>) {
    let unreachable = model.unreachable(topic).is_some();
    let state = shown(model.state_of(topic));
    let mut spans = vec![
        Span::styled(
            format!("{:>2} ", key.unwrap_or("")),
            Style::default().fg(MUTED),
        ),
        Span::raw("  ".repeat(depth as usize)),
        mark(model, topic, icons),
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
    // The kit's mark after the title: a failed start, or what is on its way.
    let unread = model.unread(&topic.id);
    let look = chat_row::look(&chat_row::RowFacts {
        state: model.state_of(topic),
        away: unreachable,
        muted: topic.muted,
        kept: topic.kept,
        unread: unread.try_into().unwrap_or(u32::MAX),
        starting: topic.start.is_some(),
        failed: topic.declared.as_ref().and_then(|d| d.failed.clone()),
        busy: model.busy(&topic.id),
        ..chat_row::RowFacts::default()
    });
    let title = spans.len() - 1;
    let failed = matches!(look.mark, Some(chat_row::Mark::Failed { .. }));
    let waits = model
        .state_of(topic)
        .is_some_and(AgentState::needs_attention);
    let must_read = draft.is_none() && (failed || waits);
    let mut flexible = None;
    if let Some(draft) = draft {
        spans.push(Span::styled("  Draft: ", Style::default().fg(DRAFT)));
        flexible = Some(spans.len());
        spans.push(Span::styled(
            crate::dialog::one_line(draft).to_string(),
            Style::default().fg(MUTED),
        ));
    } else if let Some(chat_row::Mark::Failed { label }) = &look.mark {
        flexible = Some(spans.len());
        spans.push(Span::styled(
            format!("  {label}"),
            Style::default().fg(ALARM),
        ));
    } else if let Some(chat_row::Mark::Busy { label }) = &look.mark {
        flexible = Some(spans.len());
        spans.push(Span::styled(
            format!("  {label}…"),
            Style::default().fg(MUTED),
        ));
    } else if let Some(doing) = doing(topic, unreachable, now_ms) {
        flexible = Some(spans.len());
        spans.push(Span::styled(
            format!("  {doing}"),
            Style::default().fg(MUTED),
        ));
    }
    // From one: a terminal row has no dot to stand for it. Worded as the apps' count.
    if unread > 0 {
        spans.push(Span::styled(
            format!(
                "  {}",
                vendetta_kit::chat_row::unread_count(unread.try_into().unwrap_or(u32::MAX))
            ),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ));
    }
    let marks = marks(topic, model.pinned(&topic.id), icons);
    if !marks.is_empty() {
        spans.push(Span::styled(
            format!("  {marks}"),
            Style::default().fg(MUTED),
        ));
    }
    if let Some((sandbox, on)) = topic
        .sandbox
        .as_ref()
        .and_then(|s| Some((s, s.host.clone()?)))
    {
        let muted = Style::default().fg(MUTED);
        spans.push(Span::styled(
            format!("  {} ", icons.get(Icon::Sandbox)),
            muted,
        ));
        let used = Line::from(spans.clone()).width();
        let place = vendetta_kit::place::short(
            topic.worker.as_ref().map(|worker| worker.name.clone()),
            Some(sandbox.name.clone()),
            Some(on),
            width.saturating_sub(used).max(width / 2),
        );
        let place = Span::styled(place.unwrap_or_default(), muted);
        let mut over = (used + place.width()).saturating_sub(width);
        let order = match flexible {
            Some(at) if must_read => {
                let [most, least] = WORDS_KEEP;
                vec![
                    (title, TITLE_KEEPS),
                    (at, most),
                    (at, least),
                    (title, 0),
                    (at, 0),
                ]
            }
            at => at.into_iter().chain([title]).map(|at| (at, 0)).collect(),
        };
        for (at, keeps) in order {
            over = give_way(&mut spans[at], over, keeps);
        }
        spans.push(place);
    } else if let Some(worker) = worker_tag(model, topic, icons) {
        spans.push(Span::styled(
            format!("  {worker}"),
            Style::default().fg(MUTED),
        ));
    }
    (Line::from(spans), flexible)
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
            vendetta_kit::place_fit::computer(name, WORKER_TAG)
        }
    })
}

/// The most of a worker's name its tag shows where fonts lack its icon.
const WORKER_TAG: usize = 7;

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

/// Cuts `span` by `over` cells, to no fewer than `keeps`, and to nothing where
/// no letter of it would show; how many are left to cut.
fn give_way(span: &mut Span<'static>, over: usize, keeps: usize) -> usize {
    let whole = span.width();
    if over > 0 {
        let room = whole.saturating_sub(over).max(keeps);
        let lead = span.content.len() - span.content.trim_start().len();
        span.content = if room > lead + 1 {
            clip(&span.content, room).into()
        } else {
            "".into()
        };
    }
    over.saturating_sub(whole - span.width())
}

/// A chat's row: its line, then its age at the right edge, and its last words, beneath it in `two` lines, else after it where there is room.
fn chat_item(
    mut line: Line<'static>,
    flexible: Option<usize>,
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
    // The age always shows: a long mark or draft is cut with "…" first.
    let over = (line.width() + age_width).saturating_sub(width);
    if let Some(span) = flexible.and_then(|at| line.spans.get_mut(at)) {
        give_way(span, over, 0);
    }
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
            Row::Section { id, title } => {
                // A shared one's sharer is a mark beside its name.
                let shared = model
                    .chat
                    .state
                    .groups
                    .get(id)
                    .and_then(|group| Some((&group.name, group.shared_by.as_ref()?)));
                let mut spans = vec![Span::styled(
                    shared.map_or(title, |(name, _)| name).clone(),
                    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                )];
                if let Some((_, by)) = shared {
                    spans.push(Span::styled(
                        format!(" {} {by}", icons.get(Icon::Received)),
                        Style::default().fg(MUTED),
                    ));
                }
                ListItem::new(Line::from(spans))
            }
            Row::Chat { topic, depth, .. } => {
                let key = row_key(chat_index)
                    .filter(|key| pending_page.is_none_or(|page| key.starts_with(page)));
                chat_index += 1;
                match model.topic(topic) {
                    Some(chat) => {
                        let age = vendetta_kit::words::ago(model.chat.activity(chat), now_ms);
                        let picked = picked.contains(topic);
                        let beside = age.len() + 1 + if picked { 2 } else { 0 };
                        let room = width.saturating_sub(beside);
                        let (mut line, mut flexible) =
                            chat_line(model, chat, *depth, key.as_deref(), icons, now_ms, room);
                        if picked {
                            flexible = flexible.map(|at| at + 1);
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
                        chat_item(line, flexible, words, age, *depth, width, two)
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
