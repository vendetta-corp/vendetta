//! An open chat's transcript as terminal lines: the kit's rows
//! (`rows::chat_rows`) drawn with a two-column gutter that marks the
//! selected message. The owner's own messages sit left, under You and their
//! receipt, on a raised block;
//! replies are Markdown; in-between responses fold to one line; origins,
//! notes, Progress, alerts, timers, media, and cards are drawn as the apps
//! word them; the running turn ends in its working row.
use super::cards::{self, CardHit};
use super::markdown::{
    clip, dim, emphasis, inline, link_of, link_style, markdown_lines, paragraph, spans_width,
    take_links, wrap,
};
use crate::dialog::{BLUE, FG, GREEN, MAUVE, MUTED, RAISED, RED, YELLOW};
use crate::plugin_page::{ADD_BG, DEL_BG};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use vendetta_app_wire::{
    EditStatus, LiveEdit, OriginKind, PartKind, PlanStatus, ProgressChangeKind, Receipt,
    TimerState, ToolDetail, ToolStatus,
};
use vendetta_kit::approval::{self, GroupPlace};
use vendetta_kit::log_view::{LogLine, LogLineKind};
use vendetta_kit::models::{self, Delivery, Format, Kind, Message, Sender};
#[cfg(test)]
use vendetta_kit::rows::RowsOptions;
use vendetta_kit::rows::{self, ChatRows};
use vendetta_kit::transcript::line as run_line;
use vendetta_kit::{question, row_look, team, words};

/// Cached in-memory state of one tool call's fetched detail, by tool key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ToolDetailState {
    /// `tool_detail` request is in flight.
    Loading,
    /// Reply arrived with the tool call's full input and capped output.
    Loaded(ToolDetail),
    /// Reply arrived without detail, or the call could not be fetched.
    Unavailable,
}

/// What the owner did to the transcript: the rows and cards opened, the
/// message selected, and how far it is scrolled; and what of the chat it
/// draws by.
#[derive(Clone, Debug, Default)]
pub(crate) struct TranscriptView {
    /// Folded runs (`responses-…` row IDs), live-edit cards, expandable tool
    /// rows, settled approvals, and resolved questions opened, by ID; team
    /// updates, open by default, folded.
    pub unfolded: HashSet<String>,
    /// In-memory fetched tool details for the open chat, keyed by tool key.
    /// Never persisted.
    pub tool_details: HashMap<String, ToolDetailState>,
    pub selected: Option<String>,
    /// Lines from the bottom; the caller draws the window.
    pub scroll: usize,
    /// The chat's share: `Some(linked)` in another person's chat.
    pub shared: Option<bool>,
    /// Its worker is out of reach: no buttons, nothing answered from here.
    pub read_only: bool,
    /// When the running turn began (the topic's `turn_started_ms`).
    pub turn_started_ms: Option<i64>,
    /// When this chooser first saw the turn run: its clock's start while the
    /// worker has given none, as the apps count it.
    pub seen_running_ms: Option<i64>,
    /// Since when the agent compacts its conversation, its turn running or not.
    pub compacting_ms: Option<i64>,
    /// The agent's name, above each of its replies.
    pub agent: Option<String>,
    /// `[tui] chat_width`: the widest the text runs, centered past it; 0
    /// runs it the panel's width.
    pub cap: usize,
    /// The terminal draws images: photos show inline once placed.
    pub graphics: bool,
    /// Photos placed in the terminal, by blob ID.
    pub images: std::collections::HashMap<String, super::images::Placement>,
    /// Multi-select options pressed here, by message, while the message is
    /// as it was then (`card_print`).
    pub toggled: HashMap<String, (u64, HashSet<String>)>,
}

/// What a card was drawn from: a press here counts only until it changes.
pub(crate) fn card_print(message: &Message) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    message.text.hash(&mut hasher);
    for row in &message.buttons {
        for button in row {
            button.data.hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// The drawn transcript: its lines, which lines each row and message took
/// (by row ID and message ID; a folded run's messages too once opened), and
/// the cards with buttons.
#[derive(Clone, Debug, Default)]
pub(crate) struct Transcript {
    pub lines: Vec<Line<'static>>,
    pub spans: Vec<(String, Range<usize>)>,
    pub cards: Vec<CardHit>,
    /// When a clock it shows (the working row's time, a running timer)
    /// next reads differently: drawn again from then.
    pub changes_at: Option<i64>,
    /// Photos to place, by blob ID, where the terminal draws images.
    pub wanted: Vec<String>,
    /// Where web links landed, for the view to make them hyperlinks.
    pub links: Vec<LinkHit>,
}

/// The next instant past `now_ms` a clock counting whole seconds from
/// `anchor_ms` (up or down) reads differently.
fn next_second(anchor_ms: i64, now_ms: i64) -> i64 {
    now_ms + 1000 - (now_ms - anchor_ms).rem_euclid(1000)
}

/// A web link's columns on one line of the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinkHit {
    pub line: usize,
    pub columns: Range<usize>,
    pub url: std::sync::Arc<str>,
}

/// The selection mark's columns on the left, and as many kept clear on the
/// right.
const GUTTER: usize = 2;

/// Prefix of a live-edit card's span ID in `Transcript.spans` and `TranscriptView.unfolded`.
pub(crate) const EDIT_PREFIX: &str = "edit:";
/// Prefix of an `edits_link` span ID in `Transcript.spans`.
pub(crate) const EDIT_LINK_PREFIX: &str = "edit-link:";
/// Prefix of an expandable tool row's span ID in `Transcript.spans` and `TranscriptView.unfolded`.
pub(crate) const TOOL_PREFIX: &str = "tool:";

/// The span ID of one live-edit card: unique per message step and edit key.
pub(crate) fn edit_card_id(message: &str, key: &str) -> String {
    format!("{EDIT_PREFIX}{message}:{key}")
}

/// The span ID of one expandable tool row: unique per message step and tool key.
pub(crate) fn tool_part_id(message: &str, key: &str) -> String {
    format!("{TOOL_PREFIX}{message}:{key}")
}

/// The tool key of a `tool:` span ID, if `id` names an expandable tool row.
pub(crate) fn tool_part_key(id: &str) -> Option<&str> {
    id.strip_prefix(TOOL_PREFIX)
        .and_then(|rest| rest.rsplit_once(':'))
        .map(|(_, key)| key)
        .filter(|key| !key.is_empty())
}

/// `messages`, a chat's whole list as the engine holds it, drawn `width`
/// columns wide at `now_ms`.
#[cfg(test)]
pub(crate) fn transcript(
    messages: &[Message],
    view: &TranscriptView,
    width: u16,
    now_ms: i64,
    options: &RowsOptions,
) -> Transcript {
    let rows = rows::chat_rows(messages, options);
    drawn(messages, &rows, &[], view, width, now_ms, options.running)
}

/// Cached rendered prefix of the non-writing rows before a reply being written,
/// so growing live text only lays out the writing block and working line.
#[derive(Clone)]
pub(crate) struct Prefix {
    key: u64,
    lines: Vec<Line<'static>>,
    spans: Vec<(String, Range<usize>)>,
    cards: Vec<CardHit>,
    changes_at: Option<i64>,
    wanted: Vec<String>,
    links: Vec<LinkHit>,
    last_day: Option<i64>,
    previous_id: Option<String>,
}

#[cfg(test)]
thread_local! {
    /// How many non-writing rows `drawn_cached` laid out; tests assert growing live text adds 0.
    pub(crate) static LAID_OUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn prefix_key(
    rows: &ChatRows,
    split: usize,
    quiet: &[LogLine],
    view: &TranscriptView,
    width: u16,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    width.hash(&mut h);
    view.cap.hash(&mut h);
    view.selected.hash(&mut h);
    view.shared.hash(&mut h);
    view.read_only.hash(&mut h);
    view.agent.hash(&mut h);
    view.graphics.hash(&mut h);
    view.unfolded.len().hash(&mut h);
    for id in &view.unfolded {
        id.hash(&mut h);
    }
    view.tool_details.len().hash(&mut h);
    view.images.len().hash(&mut h);
    rows.earlier.hash(&mut h);
    rows.interrupted.len().hash(&mut h);
    quiet.len().hash(&mut h);
    for line in quiet {
        line.id.hash(&mut h);
        line.after.hash(&mut h);
    }
    split.hash(&mut h);
    for row in &rows.rows[..split] {
        row.id.hash(&mut h);
        for &at in &row.messages {
            let m = &rows.shown[at];
            m.id.hash(&mut h);
            m.ts.hash(&mut h);
            m.rev.hash(&mut h);
            m.text.len().hash(&mut h);
            m.text.hash(&mut h);
            m.unlogged.hash(&mut h);
            m.interrupted.hash(&mut h);
        }
    }
    h.finish()
}

fn finalize_lines(
    raw: Vec<Line<'static>>,
    offset: usize,
    margin: usize,
    selected: Option<&Range<usize>>,
    urls: &[std::sync::Arc<str>],
    links: &mut Vec<LinkHit>,
) -> Vec<Line<'static>> {
    raw.into_iter()
        .enumerate()
        .map(|(i, line)| {
            let at = offset + i;
            let gutter = if selected.is_some_and(|range| range.contains(&at)) {
                Span::styled("▌ ", Style::default().fg(BLUE))
            } else {
                Span::raw("  ")
            };
            let mut spans = vec![Span::raw(" ".repeat(margin)), gutter];
            let mut column = margin + GUTTER;
            for mut span in line.spans {
                let width = span.width();
                if let Some((id, plain)) = link_of(span.style) {
                    span.style = plain;
                    if let Some(url) = urls.get(id) {
                        match links.last_mut() {
                            Some(LinkHit {
                                line,
                                columns,
                                url: last,
                            }) if *line == at && columns.end == column && last == url => {
                                columns.end += width;
                            }
                            _ => links.push(LinkHit {
                                line: at,
                                columns: column..column + width,
                                url: url.clone(),
                            }),
                        }
                    }
                }
                column += width;
                spans.push(span);
            }
            Line::from(spans).style(line.style)
        })
        .collect()
}

/// `rows` of `messages` drawn, with the message log's `quiet` lines between them.
pub(crate) fn drawn(
    messages: &[Message],
    rows: &ChatRows,
    quiet: &[LogLine],
    view: &TranscriptView,
    width: u16,
    now_ms: i64,
    running: bool,
) -> Transcript {
    let mut none = None;
    drawn_cached(
        messages, rows, quiet, view, width, now_ms, running, &mut none,
    )
}

/// `rows` of `messages` drawn, reusing `cache` for the non-writing rows above a reply being written.
#[allow(clippy::too_many_arguments)]
pub(crate) fn drawn_cached(
    messages: &[Message],
    rows: &ChatRows,
    quiet: &[LogLine],
    view: &TranscriptView,
    width: u16,
    now_ms: i64,
    running: bool,
    cache: &mut Option<Prefix>,
) -> Transcript {
    let split = rows
        .rows
        .iter()
        .position(|r| rows.shown[r.messages[0]].writing);
    let room = usize::from(width).saturating_sub(2 * GUTTER).max(16);
    let inner = match view.cap {
        0 => room,
        cap => room.min(cap),
    };
    let margin = (room - inner) / 2;
    let mut under: HashMap<Option<&str>, Vec<&LogLine>> = HashMap::new();
    for line in quiet {
        under.entry(line.after.as_deref()).or_default().push(line);
    }
    let prefix_end = split.unwrap_or(rows.rows.len());
    let key = split.map(|s| prefix_key(rows, s, quiet, view, width));
    let hit = key.and_then(|k| cache.as_ref().filter(|p| p.key == k).cloned());

    let mut prefix = match hit {
        Some(hit) => hit,
        None => {
            take_links();
            let mut out = Drawing {
                view,
                rows,
                all: messages,
                width: inner,
                now_ms,
                lines: Vec::new(),
                spans: Vec::new(),
                cards: Vec::new(),
                wanted: Vec::new(),
                headed: false,
                changes_at: None,
            };
            let places = approval::group_places(
                &rows
                    .shown
                    .iter()
                    .map(|m| m.approval.is_some() && !m.is_own())
                    .collect::<Vec<_>>(),
            );
            if rows.earlier {
                out.lines.push(Line::styled("↑ Earlier messages", dim()));
            }
            out.quiet(under.get(&None));
            let mut previous: Option<&Message> = None;
            let mut last_day: Option<i64> = None;
            for row in &rows.rows[..prefix_end] {
                #[cfg(test)]
                LAID_OUT.with(|n| n.set(n.get() + 1));
                let joined = matches!(
                    places[row.messages[0]],
                    GroupPlace::Middle | GroupPlace::Last
                );
                let first = &rows.shown[row.messages[0]];
                let new_day = last_day.is_none_or(|last| last != day(first.ts));
                last_day = row.messages.last().map(|&at| day(rows.shown[at].ts));
                if new_day {
                    if !out.lines.is_empty() {
                        out.lines.push(Line::default());
                    }
                    out.lines.push(day_divider(first.ts, out.width));
                }
                if !out.lines.is_empty() && !joined {
                    out.lines.push(Line::default());
                }
                let continues = previous.is_some_and(|p| rows::same_run(p, first, day));
                previous = row.messages.last().map(|&at| &rows.shown[at]);
                let start = out.lines.len();
                out.headed = !joined && !continues;
                let row_spanned = out.message(first);
                out.headed = false;
                if row
                    .messages
                    .iter()
                    .any(|&at| rows.interrupted.contains(&rows.shown[at].id))
                {
                    out.lines.push(Line::styled("■ Interrupted", dim()));
                }
                if (row.messages.iter()).any(|&at| rows.shown[at].unlogged) {
                    out.lines
                        .push(Line::styled("Not in the message log", dim()));
                }
                if !row_spanned && !first.writing {
                    out.spans.push((row.id.clone(), start..out.lines.len()));
                }
                out.quiet(under.get(&Some(row.id.as_str())));
            }
            let selected = view
                .selected
                .as_ref()
                .and_then(|id| out.spans.iter().find(|(span, _)| span == id))
                .map(|(_, range)| range.clone());
            let urls: Vec<std::sync::Arc<str>> = take_links().into_iter().map(Into::into).collect();
            let mut links = Vec::new();
            let lines = finalize_lines(out.lines, 0, margin, selected.as_ref(), &urls, &mut links);
            let built = Prefix {
                key: key.unwrap_or(0),
                lines,
                spans: out.spans,
                cards: out.cards,
                changes_at: out.changes_at,
                wanted: out.wanted,
                links,
                last_day,
                previous_id: previous.map(|m| m.id.clone()),
            };
            *cache = key.map(|_| built.clone());
            built
        }
    };

    // Draw trailing writing rows (if any) and the Working / Compacting line.
    take_links();
    let mut out = Drawing {
        view,
        rows,
        all: messages,
        width: inner,
        now_ms,
        lines: Vec::new(),
        spans: Vec::new(),
        cards: Vec::new(),
        wanted: Vec::new(),
        headed: false,
        changes_at: prefix.changes_at,
    };
    let mut previous = prefix
        .previous_id
        .as_deref()
        .and_then(|id| rows.shown.iter().find(|m| m.id == id));
    let mut last_day = prefix.last_day;
    let has_prefix = !prefix.lines.is_empty();
    for row in &rows.rows[prefix_end..] {
        let first = &rows.shown[row.messages[0]];
        let new_day = last_day.is_none_or(|last| last != day(first.ts));
        last_day = row.messages.last().map(|&at| day(rows.shown[at].ts));
        if new_day {
            if has_prefix || !out.lines.is_empty() {
                out.lines.push(Line::default());
            }
            out.lines.push(day_divider(first.ts, out.width));
        }
        if has_prefix || !out.lines.is_empty() {
            out.lines.push(Line::default());
        }
        let continues = previous.is_some_and(|p| rows::same_run(p, first, day));
        previous = row.messages.last().map(|&at| &rows.shown[at]);
        out.headed = !continues;
        out.message(first);
        out.headed = false;
        out.quiet(under.get(&Some(row.id.as_str())));
    }
    if running || view.compacting_ms.is_some() {
        let since = view.compacting_ms.unwrap_or_else(|| {
            models::turn_start(
                messages,
                view.turn_started_ms,
                view.seen_running_ms.unwrap_or(now_ms),
            )
        });
        let at = match view.compacting_ms {
            Some(_) => vendetta_kit::chat_row::COMPACTING,
            None => "Working",
        };
        let elapsed = models::elapsed_text((now_ms - since) as f64 / 1000.0);
        out.ticks(next_second(since, now_ms));
        if has_prefix || !out.lines.is_empty() {
            out.lines.push(Line::default());
        }
        out.lines.push(Line::from(vec![
            Span::styled("● ", Style::default().fg(YELLOW)),
            Span::styled(format!("{at} · {elapsed}"), dim()),
        ]));
    }
    let urls: Vec<std::sync::Arc<str>> = take_links().into_iter().map(Into::into).collect();
    let offset = prefix.lines.len();
    let tail = finalize_lines(out.lines, offset, margin, None, &urls, &mut prefix.links);
    prefix.lines.extend(tail);
    Transcript {
        lines: prefix.lines,
        spans: prefix.spans,
        cards: prefix.cards,
        changes_at: out.changes_at,
        wanted: prefix.wanted,
        links: prefix.links,
    }
}

struct Drawing<'a> {
    view: &'a TranscriptView,
    rows: &'a ChatRows,
    all: &'a [Message],
    width: usize,
    now_ms: i64,
    lines: Vec<Line<'static>>,
    spans: Vec<(String, Range<usize>)>,
    cards: Vec<CardHit>,
    wanted: Vec<String>,
    /// The message drawn starts a row: an agent's names it.
    headed: bool,
    changes_at: Option<i64>,
}

impl Drawing<'_> {
    /// A clock drawn here next reads differently at `at`.
    fn ticks(&mut self, at: i64) {
        self.changes_at = Some(self.changes_at.map_or(at, |soonest| soonest.min(at)));
    }

    /// Lines of what draws no message, together, apart from the rows around them.
    fn quiet(&mut self, lines: Option<&Vec<&LogLine>>) {
        let Some(lines) = lines else {
            return;
        };
        if !self.lines.is_empty() {
            self.lines.push(Line::default());
        }
        for line in lines {
            let mark = match line.kind {
                LogLineKind::Tools => "⚙",
                LogLineKind::Question => "?",
                LogLineKind::Approval => "!",
                LogLineKind::Note => "·",
            };
            let mut words = format!("{mark} {}", line.lead);
            if !line.what.is_empty() {
                words.push_str(&format!("  {}", line.what));
            }
            self.one_line(vec![Span::styled(plain(&words), dim())]);
        }
    }

    fn text(&mut self, text: &str, style: Style) {
        let lines = paragraph(text, style, self.width, &[], &[]);
        self.lines.extend(lines);
    }

    fn one_line(&mut self, spans: Vec<Span<'static>>) {
        let lines = wrap(&spans, self.width, Vec::new(), vec![Span::raw("  ")]);
        self.lines.extend(lines);
    }

    /// A card's buttons, drawn on the lines from `start`.
    fn card(&mut self, hit: Option<CardHit>, start: usize) {
        let lines = start..self.lines.len();
        self.cards.extend(hit.map(|hit| CardHit { lines, ..hit }));
    }

    fn message(&mut self, message: &Message) -> bool {
        let start = self.lines.len();
        let open = self.view.unfolded.contains(&message.id);
        let thread = self.rows.threads.iter().find(|t| t.id == message.id);
        if let Some(note) = &message.note {
            let to: Vec<&str> = note
                .mentions
                .iter()
                .map(|p| p.display_name.as_str())
                .collect();
            let mut head = vec![Span::styled(
                note.by.display_name.clone(),
                Style::default().fg(MAUVE).add_modifier(Modifier::BOLD),
            )];
            if !to.is_empty() {
                head.push(Span::styled(format!(" → {}", to.join(", ")), dim()));
            }
            head.push(Span::styled(format!(" · {}", time(message.ts)), dim()));
            self.one_line(head);
            let lines = markdown_lines(&message.text, self.width as u16);
            self.lines.extend(lines);
            return false;
        }
        if message.from == Sender::Owner
            && let Some(origin) = &message.origin
        {
            self.origin_card(message, origin);
            return false;
        }
        if message.is_own() {
            self.own(message);
            return false;
        }
        if self.headed && is_reply(message) {
            let name = self
                .view
                .agent
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or("Agent");
            self.one_line(vec![
                Span::styled(name.to_owned(), dim().add_modifier(Modifier::BOLD)),
                Span::styled(format!(" · {}", time(message.ts)), dim()),
            ]);
        }
        self.reply_quote(message);
        if message.is_thinking {
            self.lines.push(Line::styled("✻ Thinking", dim()));
            let lines = markdown_lines(&message.text, self.width as u16);
            self.lines.extend(lines.into_iter().map(|line| {
                Line::from(
                    line.spans
                        .into_iter()
                        .map(|s| {
                            let style = s.style.fg(MUTED);
                            s.style(style)
                        })
                        .collect::<Vec<_>>(),
                )
            }));
            return false;
        }
        if let Some(timer) = &message.timer {
            let state = match timer.state {
                TimerState::Running => {
                    if timer.ends_ms > self.now_ms {
                        self.ticks(next_second(timer.ends_ms, self.now_ms));
                    }
                    models::timer_clock(models::timer_remaining(timer.ends_ms, self.now_ms))
                }
                TimerState::Done => "done".to_owned(),
                TimerState::Cancelled => "cancelled".to_owned(),
            };
            let mut spans = vec![
                Span::styled("⏱ ", Style::default().fg(YELLOW)),
                Span::raw(plain(&message.text)),
                Span::styled(format!(" · {state}"), dim()),
            ];
            spans.extend(self.sounded_by(message));
            self.one_line(spans);
            return false;
        }
        if let Some(sound) = message.alert {
            let mut spans = vec![
                Span::styled("🔔 ", Style::default().fg(YELLOW)),
                Span::raw(plain(&message.text)),
                Span::styled(format!(" · {}", models::alert_label(sound)), dim()),
            ];
            spans.extend(self.sounded_by(message));
            self.one_line(spans);
            return false;
        }
        if rows::is_resolved_question(message) {
            let lone;
            let thread = match thread {
                Some(thread) => thread,
                None => {
                    lone = rows::QuestionThread {
                        id: message.id.clone(),
                        run: vec![message.clone()],
                        ending: rows::Ending::Resolved,
                        receipt: None,
                    };
                    &lone
                }
            };
            let lines = cards::resolved_question(thread, open, self.width);
            self.lines.extend(lines);
            return false;
        }
        if let Some(answered) = &message.answered {
            let lines = cards::answered_card(answered, thread, open, self.width);
            self.lines.extend(lines);
            return false;
        }
        if message.approval.is_some() {
            let answerable = message
                .approval
                .as_ref()
                .and_then(|a| a.answerable.as_ref());
            let buttons = !self.view.read_only
                && question::shows_buttons(
                    !message.buttons.is_empty(),
                    answerable,
                    self.view.shared,
                    true,
                );
            let (lines, hit) = cards::approval_card(message, open, buttons, self.width);
            self.lines.extend(lines);
            self.card(hit, start);
            return false;
        }
        if message.format == Format::ProgressCard
            && let Some(progress) = &message.progress
        {
            self.progress_card(progress);
            return false;
        }
        if message.format == Format::ProgressUpdate
            && let Some(update) = &message.progress_update
        {
            let changes: Vec<String> = update
                .changes
                .iter()
                .map(|change| format!("{} {}", change_word(change.kind), change.item.text))
                .collect();
            self.one_line(vec![
                Span::styled(
                    format!("Progress · {}/{}", update.done, update.total),
                    dim(),
                ),
                Span::raw(format!(" · {}", changes.join(", "))),
            ]);
            return false;
        }
        if let Some(page) = message
            .question
            .as_ref()
            .filter(|_| !message.buttons.is_empty())
        {
            let buttons = !self.view.read_only
                && question::shows_buttons(true, page.answerable.as_ref(), self.view.shared, false);
            let empty = HashSet::new();
            let toggled = self
                .view
                .toggled
                .get(&message.id)
                .filter(|(print, _)| *print == card_print(message))
                .map_or(&empty, |(_, set)| set);
            let (lines, hit) = cards::question_card(message, page, toggled, buttons, self.width);
            self.lines.extend(lines);
            self.card(hit, start);
            return false;
        }
        if message.secret.is_some() {
            self.one_line(vec![
                Span::styled("🔑 ", Style::default().fg(YELLOW)),
                Span::raw(plain(&message.text)),
            ]);
        } else if !message.parts.is_empty() {
            self.attachments(message, self.width);
            let spanned = self.parts(message, start);
            self.marks(message);
            if !message.buttons.is_empty() && !self.view.read_only {
                let (lines, hit) = cards::choice_buttons(message, self.width);
                self.lines.extend(lines);
                self.card(Some(hit), start);
            }
            if message.reply_prompt && !self.view.read_only {
                self.lines.push(Line::styled("↩ Reply to answer", dim()));
            }
            if spanned {
                if !message.edits.is_empty()
                    && let Some(url) = message.edits_link.as_deref()
                {
                    self.edit_link(url);
                }
                return true;
            }
            return false;
        } else {
            self.content(message, self.width);
        }
        if !message.buttons.is_empty() && !self.view.read_only {
            let (lines, hit) = cards::choice_buttons(message, self.width);
            self.lines.extend(lines);
            self.card(Some(hit), start);
        }
        if message.reply_prompt && !self.view.read_only {
            self.lines.push(Line::styled("↩ Reply to answer", dim()));
        }
        if !message.edits.is_empty() {
            if self.lines.len() > start {
                self.spans
                    .push((message.id.clone(), start..self.lines.len()));
            }
            for edit in &message.edits {
                self.edit_card(edit_card_id(&message.id, &edit.key), edit);
            }
            if let Some(url) = message.edits_link.as_deref() {
                self.edit_link(url);
            }
            return true;
        }
        false
    }

    /// What a root-chat alert or timer says sounded it.
    fn sounded_by(&self, message: &Message) -> Vec<Span<'static>> {
        message
            .origin
            .as_ref()
            .map(|origin| {
                vec![Span::styled(
                    format!(" · {}", models::origin_title(origin)),
                    dim(),
                )]
            })
            .unwrap_or_default()
    }

    /// Attachments and voice transcript, before text or parts.
    fn attachments(&mut self, message: &Message, width: usize) {
        for blob in &message.blobs {
            // A photo inline where the terminal draws it, else its line.
            if models::is_image(blob) && self.view.graphics {
                match self.view.images.get(&blob.id) {
                    Some(&placed) if usize::from(placed.1) <= width => {
                        self.lines.extend(super::images::rows(placed));
                        continue;
                    }
                    Some(_) => {}
                    None => self.wanted.push(blob.id.clone()),
                }
            }
            self.lines.push(attachment(message, blob, width));
        }
        if message.kind == Kind::Voice
            && let Some(transcript) = &message.transcript
        {
            self.text(transcript, emphasis(Style::default()));
        }
    }

    /// Marks summary line, when the message carries marks.
    fn marks(&mut self, message: &Message) {
        let marks = message.marks.as_ref().map_or(0, Vec::len)
            + message.page_marks.as_ref().map_or(0, Vec::len);
        if marks > 0 {
            let words = if marks == 1 {
                "1 mark".to_owned()
            } else {
                format!("{marks} marks")
            };
            self.lines.push(Line::styled(format!("✎ {words}"), dim()));
        }
    }

    /// Ordered `Message.parts`: Markdown text, expandable tool rows, and live-edit
    /// cards in the order the agent made them. Returns true when it emitted its
    /// own spans (at least one keyed tool row or edit card).
    fn parts(&mut self, message: &Message, message_start: usize) -> bool {
        let interactive = message.parts.iter().any(|part| {
            part.kind == PartKind::Edit || (part.kind == PartKind::Tool && part.key.is_some())
        });
        let mut used_message_id = false;
        for (index, part) in message.parts.iter().enumerate() {
            match part.kind {
                PartKind::Text => {
                    if part.text.is_empty() {
                        continue;
                    }
                    let seg_start = if !used_message_id {
                        message_start
                    } else {
                        self.lines.len()
                    };
                    let lines = match message.format {
                        Format::Plain | Format::Styled if message.from == Sender::Agent => {
                            paragraph(&part.text, Style::default(), self.width, &[], &[])
                        }
                        _ => markdown_lines(&part.text, self.width as u16),
                    };
                    self.lines.extend(lines);
                    if interactive && self.lines.len() > seg_start {
                        let span_id = if !used_message_id {
                            used_message_id = true;
                            message.id.clone()
                        } else {
                            format!("{}:part:{index}", message.id)
                        };
                        self.spans.push((span_id, seg_start..self.lines.len()));
                    }
                }
                PartKind::Run => {
                    if let Some(run) = &part.run {
                        self.lines.push(Line::styled(run_line(run), dim()));
                    }
                }
                // Only inside a run, whose line counts it.
                PartKind::Thinking => {}
                PartKind::Tool => {
                    if interactive && !used_message_id && self.lines.len() > message_start {
                        used_message_id = true;
                        self.spans
                            .push((message.id.clone(), message_start..self.lines.len()));
                    }
                    if let Some(key) = part.key.as_deref() {
                        self.tool_row(tool_part_id(&message.id, key), &part.text, key);
                    } else if !part.text.is_empty() {
                        let lines = wrap(
                            &[Span::styled(part.text.clone(), dim())],
                            self.width,
                            Vec::new(),
                            vec![Span::raw("  ")],
                        );
                        self.lines.extend(lines);
                    }
                }
                PartKind::Edit => {
                    if interactive && !used_message_id && self.lines.len() > message_start {
                        used_message_id = true;
                        self.spans
                            .push((message.id.clone(), message_start..self.lines.len()));
                    }
                    if let Some(edit) = part.edit.as_ref() {
                        self.edit_card(edit_card_id(&message.id, &edit.key), edit);
                    }
                }
            }
        }
        interactive
    }

    /// Its text and attachments: Markdown, or plain text as sent.
    fn content(&mut self, message: &Message, width: usize) {
        self.attachments(message, width);
        if !message.text.is_empty() {
            let lines = match message.format {
                Format::Plain | Format::Styled if message.from == Sender::Agent => {
                    paragraph(&message.text, Style::default(), width, &[], &[])
                }
                _ => markdown_lines(&message.text, width as u16),
            };
            self.lines.extend(lines);
        }
        self.marks(message);
    }

    /// The message it replies to, as a quiet line above it: its sender and
    /// what it said, as the kit quotes it (`row_look`).
    fn reply_quote(&mut self, message: &Message) {
        let quoted = if let Some(target) = &message.reply_to {
            self.all
                .iter()
                .find(|m| &m.id == target)
                .map(|m| format!("{}: {}", row_look::sender_name(m), row_look::quote(m)))
                .unwrap_or_else(|| "A message".to_owned())
        } else if let Some(item) = &message.progress_item {
            format!("Progress: {}", item.text)
        } else {
            return;
        };
        let room = self.width.saturating_sub(4);
        let line = format!("↱ {}", clip(&quoted, room));
        self.lines.push(Line::styled(line, dim()));
    }

    /// The owner's own message, on the left as a reply is: "You", its time,
    /// and what became of it above, then its text on a raised block one
    /// column wider each side than the text.
    fn own(&mut self, message: &Message) {
        let mut meta = vec![
            Span::styled(
                "You",
                Style::default().fg(BLUE).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" · {}", time(message.ts)), dim()),
        ];
        let (mark, reason) = receipt(message);
        meta.extend(mark);
        let lines = wrap(&meta, self.width, Vec::new(), Vec::new());
        self.lines.extend(lines);
        if let Some(reason) = reason {
            let lines = wrap(
                &[Span::styled(reason, dim())],
                self.width,
                Vec::new(),
                Vec::new(),
            );
            self.lines.extend(lines);
        }
        self.reply_quote(message);
        let start = self.lines.len();
        self.content(message, self.width.saturating_sub(2).max(1));
        let body: Vec<Line<'static>> = self.lines.drain(start..).collect();
        let text = body.iter().map(Line::width).max().unwrap_or(0);
        let block = Style::default().bg(RAISED);
        for line in body {
            let fill = text.saturating_sub(line.width());
            let mut spans = vec![Span::styled(" ", block)];
            spans.extend(line.spans.into_iter().map(|span| {
                let style = Style::default().fg(FG).patch(line.style).patch(span.style);
                span.style(style.bg(RAISED))
            }));
            spans.push(Span::styled(" ".repeat(fill + 1), block));
            self.lines.push(Line::from(spans));
        }
    }

    /// A prompt someone or something else sent in the owner's place: a card
    /// labelled with its sender.
    fn origin_card(&mut self, message: &Message, origin: &vendetta_app_wire::Origin) {
        if is_team_update(message) {
            self.team_update(message);
            return;
        }
        let bar = Style::default().fg(MAUVE);
        let models::KitOriginLabel { lead, name } = models::origin_label(origin);
        let mut head = vec![Span::styled("┃ ", bar), Span::styled(lead, dim())];
        if let Some(name) = name {
            head.push(Span::styled(
                format!(" {name}"),
                Style::default().fg(MAUVE).add_modifier(Modifier::BOLD),
            ));
        }
        if origin.kind == OriginKind::Person
            && let Some(via) = &origin.via
            && let Some(name) = &via.name
        {
            head.push(Span::styled(format!(" · {name}"), dim()));
        }
        head.push(Span::styled(format!(" · {}", time(message.ts)), dim()));
        self.lines.push(Line::from(head));
        let start = self.lines.len();
        self.content(message, self.width.saturating_sub(2));
        let body: Vec<Line<'static>> = self.lines.drain(start..).collect();
        for line in body {
            let mut spans = vec![Span::styled("┃ ", bar)];
            spans.extend(line.spans);
            self.lines.push(Line::from(spans));
        }
    }

    /// A team update as a card: its title, then a row a member with what it
    /// said, folded by Enter to its first line.
    fn team_update(&mut self, message: &Message) {
        let bar = Span::styled("▎ ", dim());
        let open = !self.view.unfolded.contains(&message.id);
        let width = self.width.saturating_sub(2);
        let entries = team::entries(&message.text);
        let mut head = vec![
            Span::styled("Team update", Style::default().add_modifier(Modifier::BOLD)),
            Span::styled(format!(" · {}", time(message.ts)), dim()),
        ];
        let mut body: Vec<Line<'static>> = Vec::new();
        for entry in &entries {
            let quote = match entry {
                team::Entry::Member {
                    title,
                    words,
                    quote,
                    ..
                } => {
                    let (glyph, color) = member_state(words);
                    let mut spans = vec![
                        Span::styled(format!("{glyph} "), Style::default().fg(color)),
                        Span::styled(title.clone(), Style::default().add_modifier(Modifier::BOLD)),
                        Span::raw("  "),
                    ];
                    spans.extend(inline(&compact(words), dim()));
                    body.extend(wrap(&spans, width, Vec::new(), vec![Span::raw("  ")]));
                    quote
                }
                team::Entry::Line { text, quote } => {
                    if text.starts_with("Reminder: ") {
                        head.push(Span::styled(" · Reminder", Style::default().fg(YELLOW)));
                    } else {
                        body.extend(paragraph(text, dim(), width, &[], &[]));
                    }
                    quote
                }
            };
            let Some(quote) = quote.as_deref().filter(|q| !q.trim().is_empty()) else {
                continue;
            };
            if open {
                let lines = markdown_lines(quote, width.saturating_sub(4) as u16);
                body.extend(lines.into_iter().map(|line| {
                    let mut spans = vec![Span::raw("  "), Span::styled("▎ ", dim())];
                    spans.extend(line.spans.into_iter().map(|span| {
                        let style = if span.style.fg.is_none() {
                            span.style.fg(MUTED)
                        } else {
                            span.style
                        };
                        span.style(style)
                    }));
                    Line::from(spans)
                }));
            } else {
                let mut lines = quote.lines().map(plain).filter(|line| !line.is_empty());
                let first = lines.next().unwrap_or_default();
                let more = lines.count();
                let tail = if more > 0 {
                    format!("  +{more} more")
                } else {
                    String::new()
                };
                let room = width.saturating_sub(4 + tail.chars().count());
                body.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled("▸ ", dim()),
                    Span::styled(clip(&first, room), dim()),
                    Span::styled(tail, dim()),
                ]));
            }
        }
        self.lines.push(Line::from(
            std::iter::once(bar.clone()).chain(head).collect::<Vec<_>>(),
        ));
        for line in body {
            let mut spans = vec![bar.clone()];
            spans.extend(line.spans);
            self.lines.push(Line::from(spans));
        }
    }

    fn progress_card(&mut self, progress: &vendetta_app_wire::Progress) {
        let summary = &progress.summary;
        self.lines.push(Line::from(vec![
            Span::styled("Progress", Style::default().add_modifier(Modifier::BOLD)),
            Span::styled(format!(" · {}/{}", summary.done, summary.total), dim()),
        ]));
        for phase in &progress.phases {
            if !phase.name.is_empty() {
                self.text(&phase.name, dim().add_modifier(Modifier::BOLD));
            }
            for item in &phase.items {
                let (glyph, glyph_style, text_style) = match item.status {
                    PlanStatus::Done => ("✓", Style::default().fg(GREEN), dim()),
                    PlanStatus::Active => (
                        "●",
                        Style::default().fg(YELLOW),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    PlanStatus::Pending => ("○", dim(), Style::default()),
                    PlanStatus::Blocked => ("✗", Style::default().fg(RED), Style::default()),
                    PlanStatus::Abandoned => {
                        ("⊘", dim(), dim().add_modifier(Modifier::CROSSED_OUT))
                    }
                };
                let mut spans = vec![Span::styled(format!("{glyph} "), glyph_style)];
                spans.extend(inline(&item.text, text_style));
                let lines = wrap(&spans, self.width, Vec::new(), vec![Span::raw("  ")]);
                self.lines.extend(lines);
            }
        }
    }

    /// A live-edit card: compact header with file path, +N −M, and subtle status;
    /// expanded with Enter to show its bounded diff lines using `plugin_page` colours.
    fn edit_card(&mut self, id: String, edit: &LiveEdit) {
        let open = self.view.unfolded.contains(&id);
        let start = self.lines.len();
        let bar = Span::styled(
            "▎ ",
            if edit.status == EditStatus::Failed {
                Style::default().fg(RED)
            } else {
                dim()
            },
        );
        let inner = self.width.saturating_sub(2).max(8);
        let arrow = if open { "▾ " } else { "▸ " };
        let added: u32 = edit.files.iter().map(|f| f.added).sum();
        let removed: u32 = edit.files.iter().map(|f| f.removed).sum();
        let mut tail: Vec<Span<'static>> = Vec::new();
        if !edit.files.is_empty() {
            tail.push(Span::styled(
                format!("  +{added}"),
                Style::default().fg(GREEN),
            ));
            tail.push(Span::styled(
                format!(" −{removed}"),
                Style::default().fg(RED),
            ));
            if edit.files.len() == 1 && edit.files[0].new_file {
                tail.push(Span::styled(" · new", dim()));
            }
        }
        match edit.status {
            EditStatus::Pending => tail.push(Span::styled(" · pending", dim())),
            EditStatus::Applied => tail.push(Span::styled("  ✓", Style::default().fg(GREEN))),
            EditStatus::Failed => tail.push(Span::styled("  ✗ failed", Style::default().fg(RED))),
        }
        let title = match edit.files.as_slice() {
            [] => "Edit".to_owned(),
            [file] => clean_code(&file.path),
            [first, rest @ ..] => format!("{} (+{} more)", clean_code(&first.path), rest.len()),
        };
        let path_room = inner.saturating_sub(2 + spans_width(&tail)).max(4);
        let path_style = if edit.status == EditStatus::Failed {
            dim().add_modifier(Modifier::CROSSED_OUT)
        } else {
            Style::default().fg(FG).add_modifier(Modifier::BOLD)
        };
        let mut head = vec![
            bar.clone(),
            Span::styled(arrow, dim()),
            Span::styled(clip(&title, path_room), path_style),
        ];
        head.extend(tail);
        self.lines.push(Line::from(head));

        if open {
            for (index, file) in edit.files.iter().enumerate() {
                if edit.files.len() > 1 {
                    if index > 0 {
                        self.lines.push(Line::from(vec![bar.clone()]));
                    }
                    let mut sub_tail = vec![
                        Span::styled(format!("  +{}", file.added), Style::default().fg(GREEN)),
                        Span::styled(format!(" −{}", file.removed), Style::default().fg(RED)),
                    ];
                    if file.new_file {
                        sub_tail.push(Span::styled(" · new", dim()));
                    }
                    let sub_room = inner.saturating_sub(2 + spans_width(&sub_tail)).max(4);
                    let mut sub = vec![
                        bar.clone(),
                        Span::raw("  "),
                        Span::styled(
                            clip(&clean_code(&file.path), sub_room),
                            Style::default().fg(FG).add_modifier(Modifier::BOLD),
                        ),
                    ];
                    sub.extend(sub_tail);
                    self.lines.push(Line::from(sub));
                }
                for raw in &file.lines {
                    let line = match raw.chars().next() {
                        Some('@') => {
                            let heading = clean_code(raw[1..].trim());
                            let text = if heading.is_empty() {
                                "@@".to_owned()
                            } else {
                                format!("@@ {heading}")
                            };
                            Line::from(vec![
                                bar.clone(),
                                Span::styled(clip(&text, inner), Style::default().fg(BLUE)),
                            ])
                        }
                        Some('+') => diff_line(
                            &bar,
                            "+",
                            &clean_code(&raw[1..]),
                            GREEN,
                            Some(ADD_BG),
                            inner,
                        ),
                        Some('-') => {
                            diff_line(&bar, "−", &clean_code(&raw[1..]), RED, Some(DEL_BG), inner)
                        }
                        Some(' ') => diff_line(&bar, " ", &clean_code(&raw[1..]), FG, None, inner),
                        _ => diff_line(&bar, " ", &clean_code(raw), FG, None, inner),
                    };
                    self.lines.push(line);
                }
                if file.truncated {
                    self.lines.push(Line::from(vec![
                        bar.clone(),
                        Span::styled("  … truncated", dim()),
                    ]));
                }
            }
        }
        self.spans.push((id, start..self.lines.len()));
    }

    /// An expandable tool call line (`⏺ Bash(…)` etc.): quiet one-line summary
    /// when collapsed; expanded with Enter to show its on-demand fetched input,
    /// capped output, status, and truncation notes.
    fn tool_row(&mut self, id: String, text: &str, key: &str) {
        let open = self.view.unfolded.contains(&id);
        let start = self.lines.len();
        let state = self.view.tool_details.get(key);
        let arrow = if open { "▾ " } else { "▸ " };
        let mut head = vec![
            Span::styled(arrow, dim()),
            Span::styled(
                clean_code(text),
                if open { Style::default().fg(FG) } else { dim() },
            ),
        ];
        if open && let Some(ToolDetailState::Loaded(detail)) = state {
            match detail.status {
                ToolStatus::Running => {
                    head.push(Span::styled("  ● running", Style::default().fg(YELLOW)));
                }
                ToolStatus::Ok => {
                    head.push(Span::styled("  ✓", Style::default().fg(GREEN)));
                }
                ToolStatus::Failed => {
                    head.push(Span::styled("  ✗ failed", Style::default().fg(RED)));
                }
            }
        }
        let lines = wrap(&head, self.width, Vec::new(), vec![Span::raw("  ")]);
        self.lines.extend(lines);

        if open {
            let failed = matches!(
                state,
                Some(ToolDetailState::Loaded(detail)) if detail.status == ToolStatus::Failed
            );
            let bar = Span::styled(
                "▎ ",
                if failed {
                    Style::default().fg(RED)
                } else {
                    dim()
                },
            );
            match state {
                None | Some(ToolDetailState::Loading) => {
                    self.lines
                        .push(Line::from(vec![bar, Span::styled("Loading…", dim())]));
                }
                Some(ToolDetailState::Unavailable) => {
                    self.lines.push(Line::from(vec![
                        bar,
                        Span::styled("details unavailable", dim()),
                    ]));
                }
                Some(ToolDetailState::Loaded(detail)) => {
                    let show_input = !detail.input.is_empty() || detail.input_truncated;
                    let output_text = detail.output.as_deref().unwrap_or("");
                    let show_output = !output_text.is_empty() || detail.output_truncated;
                    if show_input {
                        self.lines
                            .push(Line::from(vec![bar.clone(), Span::styled("Input", dim())]));
                        for field in &detail.input {
                            let indent = "  ".repeat(field.depth as usize + 1);
                            // A short value beside its label; else the label, then its lines under it.
                            let (head, rows) = if field.short && !field.label.is_empty() {
                                (format!("{}  ", field.label), field.text.as_str())
                            } else {
                                if !field.label.is_empty() {
                                    self.lines.push(Line::from(vec![
                                        bar.clone(),
                                        Span::styled(
                                            format!("{indent}{}", clean_code(&field.label)),
                                            dim(),
                                        ),
                                    ]));
                                }
                                (String::new(), field.text.as_str())
                            };
                            let under = if field.label.is_empty() || field.short {
                                indent.clone()
                            } else {
                                format!("{indent}  ")
                            };
                            for raw in rows.split('\n').filter(|_| !rows.is_empty()) {
                                let cleaned = clean_code(raw);
                                if cleaned.is_empty() {
                                    self.lines.push(Line::from(vec![bar.clone()]));
                                } else {
                                    let wrapped = wrap(
                                        &[
                                            Span::styled(clean_code(&head), dim()),
                                            Span::styled(cleaned, Style::default().fg(FG)),
                                        ],
                                        self.width,
                                        vec![bar.clone(), Span::raw(under.clone())],
                                        vec![bar.clone(), Span::raw(format!("{under}  "))],
                                    );
                                    self.lines.extend(wrapped);
                                }
                            }
                        }
                        if detail.input_truncated {
                            self.lines.push(Line::from(vec![
                                bar.clone(),
                                Span::styled("  … truncated", dim()),
                            ]));
                        }
                    }
                    if show_output {
                        if show_input {
                            self.lines.push(Line::from(vec![bar.clone()]));
                        }
                        self.lines
                            .push(Line::from(vec![bar.clone(), Span::styled("Output", dim())]));
                        if detail.output_truncated {
                            self.lines.push(Line::from(vec![
                                bar.clone(),
                                Span::styled("  … truncated", dim()),
                            ]));
                        }
                        if !output_text.is_empty() {
                            for raw in output_text.split('\n') {
                                let cleaned = clean_code(raw);
                                if cleaned.is_empty() {
                                    self.lines.push(Line::from(vec![bar.clone()]));
                                } else {
                                    let wrapped = wrap(
                                        &[Span::styled(cleaned, dim())],
                                        self.width,
                                        vec![bar.clone(), Span::raw("  ")],
                                        vec![bar.clone(), Span::raw("  ")],
                                    );
                                    self.lines.extend(wrapped);
                                }
                            }
                        }
                    }
                }
            }
        }
        self.spans.push((id, start..self.lines.len()));
    }

    /// Link to the running turn's full Uncommitted diff page (`vendetta://page/diff/work-…`).
    fn edit_link(&mut self, url: &str) {
        let start = self.lines.len();
        let style = link_style(
            Style::default().fg(BLUE).add_modifier(Modifier::UNDERLINED),
            url,
        );
        self.lines.push(Line::from(vec![
            Span::styled("▎ ", dim()),
            Span::styled("↗ Uncommitted diff", style),
        ]));
        self.spans
            .push((format!("{EDIT_LINK_PREFIX}{url}"), start..self.lines.len()));
    }
}

/// One unified-diff line inside an edit card, styled with `plugin_page` colours.
fn diff_line(
    bar: &Span<'static>,
    sign: &'static str,
    text: &str,
    color: Color,
    background: Option<Color>,
    inner: usize,
) -> Line<'static> {
    let text_room = inner.saturating_sub(2);
    let shown = clip(text, text_room);
    let used = 2 + spans_width(&[Span::raw(shown.clone())]);
    let pad = inner.saturating_sub(used);
    let mut sign_style = Style::default().fg(color).add_modifier(Modifier::BOLD);
    let mut text_style = Style::default().fg(color);
    let mut pad_style = Style::default();
    if let Some(bg) = background {
        sign_style = sign_style.bg(bg);
        text_style = text_style.bg(bg);
        pad_style = pad_style.bg(bg);
    }
    let mut spans = vec![
        bar.clone(),
        Span::styled(format!("{sign} "), sign_style),
        Span::styled(shown, text_style),
    ];
    if pad > 0 && background.is_some() {
        spans.push(Span::styled(" ".repeat(pad), pad_style));
    }
    Line::from(spans)
}

/// Expands tabs and strips control characters from code or paths so terminal
/// layout stays exact.
fn clean_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '\t' {
            out.push_str("    ");
        } else if !ch.is_control() {
            out.push(ch);
        }
    }
    out
}

/// Whether `message` is an agent's reply in words, its name above it;
/// cards, alerts, and timers name themselves.
fn is_reply(message: &Message) -> bool {
    message.from == Sender::Agent
        && !message.is_thinking
        && message.timer.is_none()
        && message.alert.is_none()
        && message.answered.is_none()
        && message.approval.is_none()
        && message.progress.is_none()
        && message.progress_update.is_none()
        && message.question.is_none()
        && message.secret.is_none()
        && !rows::is_resolved_question(message)
}

/// Whether `message` is a team update the worker sent, drawn as a card.
pub(crate) fn is_team_update(message: &Message) -> bool {
    message.origin.as_ref().is_some_and(|origin| {
        origin.kind == OriginKind::Worker && origin.name.as_deref() == Some("Team update")
    }) && team::entries(&message.text)
        .iter()
        .any(|entry| matches!(entry, team::Entry::Member { .. }))
}

/// A member's event in fewer words, its links kept: "finished · 2
/// background jobs · reply".
fn compact(words: &str) -> String {
    words
        .replacen("finished its turn", "finished", 1)
        .replace(" still running", "")
        .replace("; ", " · ")
        .replace(": [reply](", " · [reply](")
        .replace(". Change: [", " · Change: [")
        .replace(" Change: [", " · Change: [")
        .replace(" · · ", " · ")
}

/// A member's state as its glyph and colour, from the words of its event.
fn member_state(words: &str) -> (&'static str, ratatui::style::Color) {
    if words.starts_with("finished") {
        ("●", GREEN)
    } else if words.starts_with("asks a question") || words.starts_with("needs approval") {
        ("●", YELLOW)
    } else if words.starts_with("reported an error") || words.starts_with("hit its provider") {
        ("●", RED)
    } else {
        ("○", MUTED)
    }
}

/// Text on one line, links as their labels.
fn plain(text: &str) -> String {
    let text = models::link_labels(text).replace(['*', '`'], "");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn change_word(kind: ProgressChangeKind) -> &'static str {
    match kind {
        ProgressChangeKind::Added => "Added",
        ProgressChangeKind::Removed => "Removed",
        ProgressChangeKind::Pending => "Pending",
        ProgressChangeKind::Started => "Started",
        ProgressChangeKind::Done => "Done",
        ProgressChangeKind::Blocked => "Blocked",
        ProgressChangeKind::Abandoned => "Abandoned",
    }
}

/// A message time's calendar day in the local zone, as days since the era.
pub(crate) fn day(ts: i64) -> i64 {
    use chrono::{Datelike, TimeZone};
    chrono::Local
        .timestamp_millis_opt(ts)
        .single()
        .map_or(ts / 86_400_000, |at| i64::from(at.num_days_from_ce()))
}

/// The line that opens a day: its date centered between rules, with the
/// year when it is not this one.
fn day_divider(ts: i64, width: usize) -> Line<'static> {
    use chrono::{Datelike, TimeZone};
    let label = chrono::Local
        .timestamp_millis_opt(ts)
        .single()
        .map(|at| {
            if at.year() == chrono::Local::now().year() {
                at.format("%A %-d %B").to_string()
            } else {
                at.format("%A %-d %B %Y").to_string()
            }
        })
        .unwrap_or_default();
    let label = format!(" {label} ");
    let rule = width.saturating_sub(label.chars().count()) / 2;
    let rule = rule.min(12);
    let pad = width.saturating_sub(label.chars().count() + rule * 2) / 2;
    Line::from(vec![
        Span::raw(" ".repeat(pad)),
        Span::styled(
            format!("{}{label}{}", "─".repeat(rule), "─".repeat(rule)),
            dim(),
        ),
    ])
}

/// A message's time of day, in the local zone.
fn time(ts: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ts)
        .single()
        .map(|at| at.format("%H:%M").to_string())
        .unwrap_or_default()
}

/// What became of the owner's message: once Vendetta took it, what the
/// agent did with it; else how far it got. A refused or failed send is a
/// short red mark, its reason on a dim line of its own.
fn receipt(message: &Message) -> (Vec<Span<'static>>, Option<String>) {
    let failed = matches!(
        message.delivery,
        Some(Delivery::Failed | Delivery::Rejected)
    );
    let reason = |text: Option<&str>| {
        text.map(str::trim)
            .filter(|r| !r.is_empty())
            .map(str::to_owned)
    };
    let (text, style, why) = match (message.receipt, message.delivery) {
        (Some(receipt), _) if !failed => match receipt {
            Receipt::Waiting => (
                if message.is_held() {
                    "◷ Not sent yet"
                } else {
                    "◷ Queued"
                },
                Style::default().fg(YELLOW),
                reason(message.reason.as_deref()),
            ),
            Receipt::Read => ("Read", dim(), None),
            Receipt::Dropped => ("Not delivered", Style::default().fg(RED), None),
            Receipt::Cancelled => ("Cancelled", dim(), None),
        },
        (_, Some(Delivery::Sending)) => ("Sending…", dim(), None),
        (_, Some(Delivery::Queued)) => ("✓", dim(), None),
        (_, Some(Delivery::Delivered)) => ("✓✓", dim(), None),
        (_, Some(Delivery::Accepted)) => ("✓", Style::default().fg(GREEN), None),
        (_, Some(Delivery::Rejected)) => (
            "✗ Not taken",
            Style::default().fg(RED),
            Some(
                reason(message.reason.as_deref())
                    .unwrap_or_else(|| "The agent didn't take it.".to_owned()),
            ),
        ),
        (_, Some(Delivery::Failed)) => (
            "✗ Not sent",
            Style::default().fg(RED),
            reason(message.error.as_deref()),
        ),
        _ => return (Vec::new(), None),
    };
    (
        vec![Span::styled(" · ", dim()), Span::styled(text, style)],
        why,
    )
}

/// An attachment as one line: what it is, its name, and its size.
fn attachment(message: &Message, blob: &models::Blob, width: usize) -> Line<'static> {
    let (glyph, what) = if models::is_image(blob) {
        ("🖼", "Photo")
    } else if models::is_video(blob) {
        ("🎞", "Video")
    } else if message.kind == Kind::Voice {
        ("🎤", "Voice message")
    } else if message.kind == Kind::Speech {
        ("♪", "Spoken reply")
    } else if blob.mime.starts_with("audio/") {
        ("♪", "Audio")
    } else if blob.mime == "text/html" {
        ("◫", "Page")
    } else {
        ("📄", "File")
    };
    let mut parts = vec![blob.file_name.clone().unwrap_or_else(|| what.to_owned())];
    if let Some(seconds) = blob.duration {
        parts.push(models::timer_clock(i64::from(seconds)));
    } else if let Some(ms) = blob.duration_ms {
        parts.push(models::timer_clock(i64::from(ms / 1000)));
    }
    if models::is_gone(blob.size) {
        parts.push("no longer kept".to_owned());
    } else {
        parts.push(words::file_size(u64::from(blob.size)));
    }
    let text = clip(&format!("{glyph} {}", parts.join(" · ")), width);
    Line::styled(text, dim())
}

#[cfg(test)]
mod tests;
