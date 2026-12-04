//! An open chat's transcript as terminal lines: the kit's rows
//! (`rows::chat_rows`) drawn with a two-column gutter that marks the
//! selected message. The owner's own messages sit right with their receipt;
//! replies are Markdown; in-between responses fold to one line; origins,
//! notes, Progress, alerts, timers, media, and cards are drawn as the apps
//! word them; the running turn ends in its working row.
use super::cards::{self, CardHit};
use super::markdown::{
    clip, dim, emphasis, inline, link_of, markdown_lines, paragraph, spans_width, take_links, wrap,
};
use crate::dialog::{BLUE, FG, GREEN, MAUVE, MUTED, RAISED, RED, YELLOW};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use vendetta_app_wire::{OriginKind, PlanStatus, ProgressChangeKind, Receipt, TimerState};
use vendetta_kit::approval::{self, GroupPlace};
use vendetta_kit::models::{self, Delivery, Format, Kind, Message, Sender};
use vendetta_kit::rows::{self, ChatRows, RowsOptions};
use vendetta_kit::{question, team, words};

/// What the owner did to the transcript: the rows and cards opened, the
/// message selected, and how far it is scrolled; and what of the chat it
/// draws by.
#[derive(Clone, Debug, Default)]
pub(crate) struct TranscriptView {
    /// Folded runs (`responses-…` row IDs), settled approvals, and resolved
    /// questions opened, by ID; team updates, open by default, folded.
    pub unfolded: HashSet<String>,
    pub selected: Option<String>,
    /// Lines from the bottom; the caller draws the window.
    pub scroll: usize,
    /// The chat's share: `Some(linked)` in another person's chat.
    pub shared: Option<bool>,
    /// When the running turn began (the topic's `turn_started_ms`).
    pub turn_started_ms: Option<i64>,
    /// When this chooser first saw the turn run: its clock's start while the
    /// worker has given none, as the apps count it.
    pub seen_running_ms: Option<i64>,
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

/// `messages`, a chat's whole list as the engine holds it, drawn `width`
/// columns wide at `now_ms`.
pub(crate) fn transcript(
    messages: &[Message],
    view: &TranscriptView,
    width: u16,
    now_ms: i64,
    options: &RowsOptions,
) -> Transcript {
    let rows = rows::chat_rows(messages, options);
    take_links();
    let room = usize::from(width).saturating_sub(2 * GUTTER).max(16);
    let inner = match view.cap {
        0 => room,
        cap => room.min(cap),
    };
    let margin = (room - inner) / 2;
    let mut out = Drawing {
        view,
        rows: &rows,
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
    // The row before's message, while it can head a run; the day it ended.
    let mut previous: Option<&Message> = None;
    let mut last_day: Option<i64> = None;
    for (index, row) in rows.rows.iter().enumerate() {
        let joined = !row.folded
            && matches!(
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
        // A run of one sender's messages names it once, as the apps head it.
        let continues = previous.is_some_and(|p| !row.folded && rows::same_run(p, first, day));
        previous = if row.folded {
            None
        } else {
            row.messages.last().map(|&at| &rows.shown[at])
        };
        let start = out.lines.len();
        if row.folded {
            out.folded(row, Some(index) == rows.working);
        } else {
            out.headed = !joined && !continues;
            out.message(&rows.shown[row.messages[0]]);
            out.headed = false;
        }
        // One mark a row, as the apps draw it.
        if row
            .messages
            .iter()
            .any(|&at| rows.interrupted.contains(&rows.shown[at].id))
        {
            out.lines.push(Line::styled("■ Interrupted", dim()));
        }
        out.spans.push((row.id.clone(), start..out.lines.len()));
    }
    if options.running {
        let since = view.turn_started_ms.unwrap_or_else(|| {
            models::turn_start(messages, view.seen_running_ms.unwrap_or(now_ms))
        });
        let elapsed = models::elapsed_text((now_ms - since) as f64 / 1000.0);
        out.ticks(next_second(since, now_ms));
        if !out.lines.is_empty() {
            out.lines.push(Line::default());
        }
        out.lines.push(Line::from(vec![
            Span::styled("● ", Style::default().fg(YELLOW)),
            Span::styled(format!("Working · {elapsed}"), dim()),
        ]));
    }
    let Drawing {
        lines,
        spans,
        cards,
        changes_at,
        wanted,
        ..
    } = out;
    let selected = view
        .selected
        .as_ref()
        .and_then(|id| spans.iter().find(|(span, _)| span == id))
        .map(|(_, range)| range.clone());
    let urls: Vec<std::sync::Arc<str>> = take_links().into_iter().map(Into::into).collect();
    let mut links = Vec::new();
    let lines = lines
        .into_iter()
        .enumerate()
        .map(|(at, line)| {
            let gutter = if selected.as_ref().is_some_and(|range| range.contains(&at)) {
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
                            // One link's words in a row are one hit.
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
        .collect();
    Transcript {
        lines,
        spans,
        cards,
        changes_at,
        wanted,
        links,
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

    fn text(&mut self, text: &str, style: Style) {
        let lines = paragraph(text, style, self.width, &[], &[]);
        self.lines.extend(lines);
    }

    fn one_line(&mut self, spans: Vec<Span<'static>>) {
        let lines = wrap(&spans, self.width, Vec::new(), vec![Span::raw("  ")]);
        self.lines.extend(lines);
    }

    /// A run of in-between responses: one line, opened to each of them.
    fn folded(&mut self, row: &rows::Row, working: bool) {
        let open = self.view.unfolded.contains(&row.id);
        let arrow = if open { "▾" } else { "▸" };
        let mut spans = vec![Span::styled(
            format!("{arrow} {}", rows::folded_label(row.messages.len())),
            dim(),
        )];
        // While the turn works, the newest line of what it said.
        if working && !open {
            let last = &self.rows.shown[*row.messages.last().unwrap()];
            let line = models::latest_line(&last.text);
            if !line.is_empty() {
                let style = dim();
                spans.push(Span::styled(" · ", dim()));
                let room = self.width.saturating_sub(spans_width(&spans));
                spans.push(Span::styled(clip(&line, room), style));
            }
            self.lines.push(Line::from(spans));
        } else {
            self.one_line(spans);
        }
        if open {
            for &at in &row.messages {
                self.lines.push(Line::default());
                let start = self.lines.len();
                let message = &self.rows.shown[at];
                self.message(message);
                self.spans
                    .push((message.id.clone(), start..self.lines.len()));
            }
        }
    }

    fn message(&mut self, message: &Message) {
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
            return;
        }
        if message.from == Sender::Owner
            && let Some(origin) = &message.origin
        {
            self.origin_card(message, origin);
            return;
        }
        if message.is_own() {
            self.own(message);
            return;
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
        self.reply_quote(message, false);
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
            return;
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
            return;
        }
        if let Some(sound) = message.alert {
            let mut spans = vec![
                Span::styled("🔔 ", Style::default().fg(YELLOW)),
                Span::raw(plain(&message.text)),
                Span::styled(format!(" · {}", models::alert_label(sound)), dim()),
            ];
            spans.extend(self.sounded_by(message));
            self.one_line(spans);
            return;
        }
        if rows::is_resolved_question(message) {
            let run = thread.map_or(std::slice::from_ref(message), |t| t.run.as_slice());
            let ending = thread.map_or(rows::Ending::Resolved, |t| t.ending);
            let lines = cards::resolved_question(run, ending, open, self.width);
            self.lines.extend(lines);
            return;
        }
        if let Some(answered) = &message.answered {
            let run = thread.map(|t| t.run.as_slice());
            let lines = cards::answered_card(answered, run, open, self.width);
            self.lines.extend(lines);
            return;
        }
        if message.approval.is_some() {
            let answerable = message
                .approval
                .as_ref()
                .and_then(|a| a.answerable.as_ref());
            let buttons = question::shows_buttons(
                !message.buttons.is_empty(),
                answerable,
                self.view.shared,
                true,
            );
            let (lines, hit) = cards::approval_card(message, open, buttons, self.width);
            self.lines.extend(lines);
            self.cards.extend(hit);
            return;
        }
        if message.format == Format::ProgressCard
            && let Some(progress) = &message.progress
        {
            self.progress_card(progress);
            return;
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
            return;
        }
        if let Some(page) = message
            .question
            .as_ref()
            .filter(|_| !message.buttons.is_empty())
        {
            let buttons =
                question::shows_buttons(true, page.answerable.as_ref(), self.view.shared, false);
            let empty = HashSet::new();
            let toggled = self
                .view
                .toggled
                .get(&message.id)
                .filter(|(print, _)| *print == card_print(message))
                .map_or(&empty, |(_, set)| set);
            let (lines, hit) = cards::question_card(message, page, toggled, buttons, self.width);
            self.lines.extend(lines);
            self.cards.extend(hit);
            return;
        }
        if message.secret.is_some() {
            self.one_line(vec![
                Span::styled("🔑 ", Style::default().fg(YELLOW)),
                Span::raw(plain(&message.text)),
            ]);
        } else {
            self.content(message, self.width);
        }
        if !message.buttons.is_empty() {
            let (lines, hit) = cards::choice_buttons(message, self.width);
            self.lines.extend(lines);
            self.cards.push(hit);
        }
        if message.reply_prompt {
            self.lines.push(Line::styled("↩ Reply to answer", dim()));
        }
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

    /// Its text and attachments: Markdown, or plain text as sent.
    fn content(&mut self, message: &Message, width: usize) {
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
        if !message.text.is_empty() {
            let lines = match message.format {
                Format::Plain | Format::Styled if message.from == Sender::Agent => {
                    paragraph(&message.text, Style::default(), width, &[], &[])
                }
                _ => markdown_lines(&message.text, width as u16),
            };
            self.lines.extend(lines);
        }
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

    /// The message it replies to, as a quiet line above it.
    fn reply_quote(&mut self, message: &Message, right: bool) {
        let quoted = if let Some(target) = &message.reply_to {
            self.all
                .iter()
                .find(|m| &m.id == target)
                .map(|m| m.preview())
                .unwrap_or_else(|| "A message".to_owned())
        } else if let Some(item) = &message.progress_item {
            format!("Progress: {}", item.text)
        } else {
            return;
        };
        let room = self.width.saturating_sub(4);
        let line = format!("↱ {}", clip(&quoted, room));
        let pad = if right {
            self.width
                .saturating_sub(spans_width(&[Span::raw(line.clone())]))
        } else {
            0
        };
        self.lines.push(Line::from(vec![
            Span::raw(" ".repeat(pad)),
            Span::styled(line, dim()),
        ]));
    }

    /// The owner's own message: on the right, on a raised block one column
    /// wider each side than its text, then its time and what became of it.
    fn own(&mut self, message: &Message) {
        let bubble = (self.width * 4 / 5).max(16).min(self.width);
        self.reply_quote(message, true);
        let start = self.lines.len();
        self.content(message, bubble.saturating_sub(2).max(1));
        let right = |line: Line<'static>, width: usize| {
            let pad = width.saturating_sub(line.width());
            let mut spans = vec![Span::raw(" ".repeat(pad))];
            spans.extend(line.spans);
            Line::from(spans)
        };
        let body: Vec<Line<'static>> = self.lines.drain(start..).collect();
        let text = body.iter().map(Line::width).max().unwrap_or(0);
        let block = Style::default().bg(RAISED);
        for line in body {
            // Lines keep their left edge: the block sits right.
            let fill = text.saturating_sub(line.width());
            let mut spans = vec![
                Span::raw(" ".repeat(self.width.saturating_sub(text + 2))),
                Span::styled(" ", block),
            ];
            spans.extend(line.spans.into_iter().map(|span| {
                let style = Style::default().fg(FG).patch(line.style).patch(span.style);
                span.style(style.bg(RAISED))
            }));
            spans.push(Span::styled(" ".repeat(fill + 1), block));
            self.lines.push(Line::from(spans));
        }
        let mut meta = vec![
            Span::styled(
                "You",
                Style::default().fg(BLUE).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" · {}", time(message.ts)), dim()),
        ];
        let (mark, reason) = receipt(message);
        meta.extend(mark);
        let mut lines = wrap(&meta, self.width, Vec::new(), Vec::new());
        if let Some(reason) = reason {
            lines.extend(wrap(
                &[Span::styled(reason, dim())],
                self.width,
                Vec::new(),
                Vec::new(),
            ));
        }
        for line in lines {
            let line = right(line, self.width);
            self.lines.push(line);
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
            Receipt::Waiting => ("◷ Waiting", Style::default().fg(YELLOW), None),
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
