//! Ratatui rendering for Chats, the preview chat panel, transcript, headers, and dialogs.
use super::model::live::Older;
use super::{
    ChatAction, ChatView, Dialog, Drawn, Focus, Link, Start, TOAST, WARNING, attaching, help, list,
    nav, now_ms, queue, transcript,
};
use crate::dialog::{FG, MUTED, RED, YELLOW};
use ratatui::{
    prelude::*,
    widgets::{Clear, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthStr;
use vendetta_app_wire::{DeletionState, TopicLacks};
use vendetta_kit::mentions;
use vendetta_kit::models::{AgentState, Topic};
use vendetta_ui_common::icons::{Icon, IconSet};

pub(super) fn hyperlinks(
    buffer: &mut ratatui::buffer::Buffer,
    area: Rect,
    origin: &[Option<usize>],
    links: &[transcript::LinkHit],
) {
    use ratatui::buffer::CellDiffOption;
    use std::hash::{Hash, Hasher};
    for (row, line) in origin.iter().enumerate().take(area.height as usize) {
        let Some(line) = line else { continue };
        for link in links.iter().filter(|link| link.line == *line) {
            // Control characters would end the sequence early.
            if link.url.chars().any(char::is_control) {
                continue;
            }
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            link.url.hash(&mut hasher);
            let open = format!("\x1b]8;id={:x};{}\x1b\\", hasher.finish() as u32, link.url);
            let y = area.y + row as u16;
            for column in link.columns.clone() {
                let Ok(x) = u16::try_from(column) else { break };
                if x >= area.width {
                    break;
                }
                let Some(cell) = buffer.cell_mut((area.x + x, y)) else {
                    break;
                };
                let symbol = cell.symbol().to_owned();
                // The rest of a wide character.
                if symbol.is_empty() {
                    continue;
                }
                let width = unicode_width::UnicodeWidthStr::width(symbol.as_str()).max(1) as u16;
                cell.set_symbol(&format!("{open}{symbol}\x1b]8;;\x1b\\"));
                cell.set_diff_option(CellDiffOption::ForcedWidth(
                    std::num::NonZeroU16::new(width).expect("at least one"),
                ));
            }
        }
    }
}

impl ChatView {
    /// and while written in.
    pub(crate) fn draw_panel(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        icons: &IconSet,
        hints: (String, String),
    ) {
        self.leave_saved();
        self.panel_hint = Some(hints);
        self.list_area = Rect::default();
        self.transcript_area = Rect::default();
        let words = match &self.start {
            Start::Planning(_) if self.elsewhere().is_some() => Some(self.link_words()),
            Start::Planning(_) => Some("Connecting to the app plugin…".to_owned()),
            Start::Off(off) => Some(off.words(&self.retry_label())),
            _ if self.elsewhere().is_some() && !self.model.online() => Some(self.link_words()),
            _ if self.open().is_none() => {
                let listed_soon = || "Its chat shows as soon as the app lists it.".to_owned();
                Some(self.sought_elsewhere().unwrap_or_else(listed_soon))
            }
            _ => None,
        };
        match words {
            Some(words) => frame.render_widget(
                Paragraph::new(words)
                    .style(Style::default().fg(MUTED))
                    .wrap(Wrap { trim: true }),
                area,
            ),
            None => self.draw_chat(frame, area, icons, now_ms()),
        }
        self.draw_reader(frame, area);
    }

    // MARK: Drawing

    /// Clears a toast shown longer than it stays.
    pub(super) fn expire_toast(&mut self, now: std::time::Instant) {
        let Some(toast) = &self.model.toast else {
            self.toast_shown = None;
            return;
        };
        match &self.toast_shown {
            Some((shown, since)) if shown == toast => {
                let stays = if toast.1 { WARNING } else { TOAST };
                if now.duration_since(*since) >= stays {
                    self.model.toast = None;
                    self.toast_shown = None;
                }
            }
            _ => self.toast_shown = Some((toast.clone(), now)),
        }
    }

    pub(crate) fn draw(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        icons: &IconSet,
        compact: bool,
        status: Option<(&str, bool)>,
    ) {
        self.offer_hosts();
        let now = now_ms();
        let [top, body, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(area);
        frame.render_widget(Paragraph::new(self.top_line()), top);
        if matches!(self.start, Start::Planning(_) | Start::Off(_)) {
            let words = match &self.start {
                Start::Off(off) => off.words(&self.retry_label()),
                _ if self.elsewhere().is_some() => self.link_words(),
                _ => "Connecting to the app plugin…".into(),
            };
            frame.render_widget(
                Paragraph::new(words)
                    .style(Style::default().fg(FG))
                    .wrap(Wrap { trim: true }),
                body.inner(Margin::new(2, 1)),
            );
        } else {
            let saved = self.model.log.shown;
            self.model.log.seen = false;
            if saved {
                self.see_log();
            }
            let open = self.reading().is_some();
            let (list_area, chat_area) = if compact {
                if open && self.focus != Focus::List && self.focus != Focus::Search {
                    (None, Some(body))
                } else {
                    (Some(body), None)
                }
            } else {
                let [left, right] =
                    Layout::horizontal([Constraint::Percentage(36), Constraint::Min(20)])
                        .areas(body);
                (Some(left), Some(right))
            };
            self.list_area = list_area.unwrap_or_default();
            self.transcript_area = Rect::default();
            if let Some(mut area) = list_area.filter(|_| saved) {
                // The ages end short of the chat beside.
                area.width = area.width.saturating_sub(u16::from(chat_area.is_some()));
                self.draw_saved_list(frame, area, icons, now);
            } else if let Some(area) = list_area {
                list::draw(
                    frame,
                    area,
                    &self.model,
                    &self.rows,
                    list::Cursor {
                        selected: self.selected,
                        page: self.page,
                        picked: &self.picked,
                        focused: self.focus == Focus::List,
                    },
                    icons,
                    now,
                );
            }
            if let Some(area) = chat_area {
                if saved {
                    self.draw_saved_chat(frame, area, now);
                } else if open {
                    self.draw_chat(frame, area, icons, now);
                } else {
                    self.draw_no_chat(frame, area);
                }
            }
        }
        self.expire_toast(std::time::Instant::now());
        let status = status
            .map(|(text, warn)| (text.to_owned(), warn))
            .or_else(|| self.model.toast.clone());
        let line = match status {
            Some((text, warning)) => {
                Line::styled(text, Style::default().fg(if warning { RED } else { FG }))
            }
            None => Line::styled(
                fit_hints(&self.hints(), bottom.width.into()),
                Style::default().fg(MUTED),
            ),
        };
        frame.render_widget(Paragraph::new(line), bottom);
        self.draw_open_dialog(frame);
        if self.help {
            let pages = nav::help_rows(
                &self.nav_letters(),
                &self.keys.label(ChatAction::GoToPage).unwrap_or_default(),
            );
            help::draw_help(frame, area, &self.keys, &pages, &mut self.help_scroll);
        }
        self.draw_reader(frame, area);
    }

    pub(super) fn top_line(&self) -> Line<'static> {
        let saved = self.model.log.shown;
        let (title, query) = match saved {
            true => ("All chats", &self.model.log.query),
            false => ("Chats", &self.filter.query),
        };
        let mut spans = vec![Span::styled(
            title,
            Style::default().fg(FG).add_modifier(Modifier::BOLD),
        )];
        let place = self.place();
        if !place.is_empty() {
            spans.push(Span::styled(
                format!("  on {place}"),
                Style::default().fg(if self.on_another_computer().is_some() {
                    crate::dialog::BLUE
                } else {
                    MUTED
                }),
            ));
        }
        let link = match (&self.start, &self.model.link) {
            (_, Link::Waiting(_)) if self.elsewhere().is_some() => {
                Some((self.link_words(), YELLOW))
            }
            (Start::Live(_), Link::Connecting) => Some(("Connecting…".into(), YELLOW)),
            (Start::Live(_), Link::Waiting(seconds)) => Some((
                format!("Offline · trying again in {}s", seconds.ceil() as u64),
                YELLOW,
            )),
            (Start::Live(_), Link::Refused { message, .. }) => Some((message.clone(), RED)),
            _ => None,
        };
        if let Some((text, color)) = link {
            spans.push(Span::styled(
                format!("  {text}"),
                Style::default().fg(color),
            ));
        }
        if !saved && !matches!(self.start, Start::Planning(_) | Start::Off(_)) {
            let (need, unread) = self.waiting_counts();
            if need > 0 {
                spans.push(Span::styled(
                    format!("  {need} need you"),
                    Style::default().fg(YELLOW),
                ));
            }
            if unread > 0 {
                spans.push(Span::styled(
                    format!("  {unread} unread"),
                    Style::default().fg(crate::dialog::MAUVE),
                ));
            }
        }
        if self.focus == Focus::Search || !query.is_empty() {
            spans.push(Span::styled(format!("  /{query}"), Style::default().fg(FG)));
            if self.focus == Focus::Search {
                spans.push(Span::styled("▏", Style::default().fg(FG)));
            }
        }
        if let Some(project) = self.filter.project.as_ref().filter(|_| !saved) {
            spans.push(Span::styled(
                format!("  {project}"),
                Style::default().fg(MUTED),
            ));
        }
        Line::from(spans)
    }

    /// Counts of what waits beside the title: chats needing the owner, and
    /// unread replies in the others.
    pub(super) fn waiting_counts(&self) -> (usize, usize) {
        let (mut need, mut unread) = (0, 0);
        for topic in self.model.chat.state.topics.values() {
            let state = self.model.counted(topic);
            if state.is_some_and(AgentState::waits_on_owner) {
                need += 1;
            } else if !topic.muted {
                unread += self.model.unread(&topic.id);
            }
        }
        (need, unread)
    }

    /// Whether the terminal's cursor shows: only in the message box being
    /// written in, never over its idle hint.
    pub(super) fn shows_cursor(&self) -> bool {
        self.focus == Focus::Composer
    }

    /// The open chat's footer, with the owner's keys, most needed first.
    pub(super) fn chat_hints(&self) -> String {
        use ChatAction as A;
        let keys = &self.keys;
        let mut hints: Vec<String> = Vec::new();
        let mut add = |key: Option<String>, what: &str| {
            if let Some(key) = key {
                hints.push(format!("{key} {what}"));
            }
        };
        add(keys.label(A::FocusComposer), "message");
        add(keys.label(A::CloseChat), "close");
        add(keys.label(A::NextWaiting), "needs you");
        add(keys.pair(A::SelectPrevious, A::SelectNext), "select");
        add(keys.pair(A::ScrollUp, A::ScrollDown), "scroll");
        add(keys.pair(A::HalfPageUp, A::HalfPageDown), "half page");
        add(keys.label(A::MessageActions), "actions");
        add(keys.label(A::FindInChat), "find");
        add(keys.label(A::Reply), "reply");
        add(Some("1–9".to_owned()), "pick");
        if (self.open()).is_none_or(|t| !t.headless && t.group_chat.is_none()) {
            add(keys.label(A::OpenPane), "terminal");
        }
        add(keys.label(A::CheatSheet), "keys");
        hints.join(" · ")
    }

    /// The footer's keys, most needed first; the last, `?`, always shows.
    pub(super) fn hints(&self) -> String {
        match self.focus {
            Focus::Composer if self.composer.mention_open() => {
                let project = match self.composer.mention_bar() {
                    true => "Shift+Tab project · ",
                    false => "",
                };
                format!("{project}Tab or Enter name it · ↑↓ pick · Esc close")
            }
            Focus::Composer if self.composer.menu_open() => {
                "Tab complete · ↑↓ pick · Enter send as typed · Esc close the menu".into()
            }
            Focus::Composer if self.open_group().is_some() => {
                "Enter send · Alt+Enter new line · @ names an agent · Esc leave".into()
            }
            Focus::Composer => {
                "Enter send · Alt+Enter new line · Ctrl+Enter/Alt+Q queue · Esc leave".into()
            }
            Focus::Search => "Type to filter · Enter keep · Esc clear".into(),
            _ if self.model.log.shown => self.saved_hints(),
            Focus::Chat => self.chat_hints(),
            Focus::List => {
                let all = self.keys.label(ChatAction::AllChats);
                let all = all.map_or(String::new(), |key| format!("{key} all chats · "));
                let terminal = if self.open().is_some_and(|t| t.headless) {
                    ""
                } else {
                    "Ctrl+O terminal · "
                };
                format!(
                    "1–9 open · Tab needs you · / search · n new · {all}Ctrl+G agents · {terminal}? keys"
                )
            }
        }
    }

    /// Beside the list with no chat open: how to open one.
    pub(super) fn draw_no_chat(&self, frame: &mut Frame, area: Rect) {
        // The shortest of each action's keys: Tab, not Alt+Shift+↓.
        let label = |action| {
            self.keys
                .labels(action)
                .into_iter()
                .min_by_key(String::len)
                .unwrap_or_default()
        };
        let hint = format!(
            "1–9 opens a chat · {} the next needing you · {} a new agent",
            label(ChatAction::NextWaiting),
            label(ChatAction::NewAgent),
        );
        draw_note(frame, area, "No chat open", &hint);
    }

    /// An open chat with nothing to show yet, as the apps say it.
    pub(super) fn empty_note(&self, topic: &Topic) -> Option<(String, String)> {
        if topic.start.is_some() || topic.lacks.is_some() {
            return None;
        }
        if self.model.unreachable(topic).is_some() {
            let name = topic
                .worker
                .as_ref()
                .map_or("Its worker", |w| w.name.as_str());
            return Some((
                format!("{name} can't be reached"),
                "Its messages show once it can be reached again.".into(),
            ));
        }
        if let Some(group) = &topic.group_chat {
            if group.members.iter().all(|it| it.left) {
                let how = format!("{} → Agents adds one.", self.actions_label());
                return Some(("No agent is in this group".into(), how));
            }
            let how = "Name an agent with @ to ask it.".to_owned();
            return Some(("No messages yet".into(), how));
        }
        Some(("No messages yet".into(), "Send a prompt to start.".into()))
    }

    pub(super) fn draw_chat(&mut self, frame: &mut Frame, area: Rect, icons: &IconSet, now: i64) {
        let Some(topic) = self.open().cloned() else {
            return;
        };
        let actions = self.actions_label();
        let read_only = self
            .model
            .read_only(&topic)
            .map(|note| match &topic.deletion {
                Some(deletion) if deletion.state == DeletionState::Waits => {
                    format!("{note}. {actions} takes it back.")
                }
                _ if topic.group_chat.is_some() => format!("{note} {actions} deletes it."),
                _ if self.model.moving.contains_key(&topic.id) => {
                    if let Some(from) = self.model.moving[&topic.id].from.as_deref() {
                        format!("{note}. {actions} → Stay on {from}.")
                    } else {
                        note
                    }
                }
                _ => note,
            });
        let waiting_move = self.model.waiting_move_note(&topic).map(|note| {
            if let Some(from) = self
                .model
                .moving
                .get(&topic.id)
                .and_then(|m| m.from.as_deref())
            {
                format!("{note}. {actions} → Stay on {from}.")
            } else {
                note
            }
        });
        let refused = topic.deletion_note().filter(|note| !note.instead);
        let group = self.model.group_view(&topic.id);
        let queue = match &group {
            Some(view) => {
                let strip = self.group_strip(&topic, view, icons);
                Paragraph::new(strip).wrap(Wrap { trim: true })
            }
            None => Paragraph::new(self.queue_lines(&topic.id)),
        };
        self.composer.members =
            (group.as_ref()).map(|view| view.members.iter().map(|it| it.name.clone()).collect());
        // What is said over the message box before the message goes.
        let (people, held) = self.note_people();
        let says = match (&group, people.is_empty()) {
            (Some(view), _) => self.group_says(&topic, view),
            (None, true) => None,
            (None, false) => Some(match held {
                Some(held) => format!("{} {held}", mentions::NOTE_WARNING),
                None => mentions::NOTE_WARNING.to_owned(),
            }),
        };
        let says = says.map(|words| {
            let style = Style::default().fg(crate::dialog::YELLOW);
            let words = Line::styled(crate::dialog::one_line(&words).into_owned(), style);
            Paragraph::new(words).wrap(Wrap { trim: true })
        });
        let says_height = (says.as_ref()).map_or(0, |says| says.line_count(area.width) as u16);
        let start = Paragraph::new(self.start_lines(&topic, now)).wrap(Wrap { trim: true });
        let start_height = match topic.start {
            // Never all of the room: the chat keeps some.
            Some(_) => (start.line_count(area.width) as u16).min(area.height / 3),
            None => 0,
        };
        let composer_height = if read_only.is_some() {
            2
        } else {
            self.composer.height(area.width, area.height, &self.images) + says_height
        };
        // The title row, then a blank line before the transcript.
        let [header, body, starting, queued, kept, composer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(start_height),
            Constraint::Length(queue.line_count(area.width) as u16),
            Constraint::Length(u16::from(refused.is_some() || waiting_move.is_some())),
            Constraint::Length(composer_height),
        ])
        .areas(area);
        frame.render_widget(Paragraph::new(self.header(&topic, icons, now)), header);
        self.draw_transcript(frame, body, &topic, now);
        self.draw_find_and_menu(frame, body);
        frame.render_widget(start, starting);
        frame.render_widget(queue, queued);
        if let Some(note) = refused {
            let words = format!("{} · {actions} dismisses this", note.text);
            frame.render_widget(
                Paragraph::new(Line::styled(
                    crate::dialog::one_line(&words),
                    Style::default().fg(crate::dialog::YELLOW),
                )),
                kept,
            );
        } else if let Some(words) = waiting_move {
            frame.render_widget(
                Paragraph::new(Line::styled(
                    crate::dialog::one_line(&words),
                    Style::default().fg(MUTED),
                )),
                kept,
            );
        }
        match read_only {
            Some(note) => frame.render_widget(
                Paragraph::new(note)
                    .style(Style::default().fg(MUTED))
                    .wrap(Wrap { trim: true }),
                composer,
            ),
            None => {
                let mut area = composer;
                if let Some(says) = says {
                    let height = says_height.min(area.height);
                    frame.render_widget(says, Rect { height, ..area });
                    area.y += height;
                    area.height -= height;
                }
                let empty: Vec<(String, String)> = Vec::new();
                let commands = self.model.commands.get(&topic.id).unwrap_or(&empty);
                let loading = self.model.commands_loading(&topic.id);
                let mentions = self.mentions(icons, now);
                self.composer.focused.set(self.focus == Focus::Composer);
                let cursor =
                    self.composer
                        .draw(frame, area, commands, loading, &mentions, &self.images);
                // The terminal's cursor only in a box that takes the keys.
                if let Some(at) = cursor.filter(|_| self.shows_cursor()) {
                    frame.set_cursor_position(at);
                }
                // On its rule, from the right: the panel's keys, then what the agent runs on.
                let mut end = area.width;
                let mut on_rule = |frame: &mut Frame, words: Line<'static>| {
                    let width = (words.width() as u16).min(end);
                    end -= width;
                    let rule = Rect {
                        x: area.x + end,
                        width,
                        height: 1,
                        ..area
                    };
                    frame.render_widget(Paragraph::new(words), rule);
                    end
                };
                let mut room = area.width.saturating_sub(1);
                if self.focus == Focus::Composer
                    && let Some((_, typing)) = &self.panel_hint
                {
                    let words = Line::styled(format!(" {typing} "), Style::default().fg(MUTED));
                    room = on_rule(frame, words);
                }
                let room = usize::from(room).saturating_sub(self.composer.rule_words.get() + 1);
                if let Some((info, _)) = self
                    .model
                    .infos
                    .get(&topic.id)
                    .and_then(|i| i.read.as_ref())
                    && let Some(mut words) = super::usage::facts(info, room)
                {
                    if self.panel_hint.is_none() || self.focus != Focus::Composer {
                        words.push_span(Span::styled("─", Style::default().fg(MUTED)));
                    }
                    on_rule(frame, words);
                }
                if self.focus != Focus::Composer && self.composer.text().is_empty() {
                    let line = Rect {
                        y: area.y + area.height.saturating_sub(1),
                        height: 1,
                        ..area
                    };
                    // Over the composer's own hint, which is longer.
                    frame.render_widget(Clear, line);
                    let hint = self
                        .panel_hint
                        .as_ref()
                        .map(|(idle, _)| idle.clone())
                        .unwrap_or_else(|| "Enter to write a message".to_owned());
                    frame.render_widget(
                        Paragraph::new(Line::styled(hint, Style::default().fg(MUTED))),
                        line,
                    );
                }
            }
        }
    }

    /// What a group is at, over the message box, with the key that shows its agents.
    fn group_strip(
        &self,
        topic: &Topic,
        view: &vendetta_kit::group::GroupView,
        icons: &IconSet,
    ) -> Vec<Line<'static>> {
        let Some(says) = &view.says else {
            return Vec::new();
        };
        let state = list::shown(Some(topic.state));
        let glyph = match topic.state {
            // Something waits, and nothing runs.
            AgentState::Idle => icons.get(Icon::Clock),
            _ => state.map_or("", |state| state.icon(icons)),
        };
        vec![Line::from(vec![
            Span::styled(
                format!("{glyph} "),
                Style::default().fg(crate::plugin_page::state_color(state)),
            ),
            Span::styled(says.clone(), Style::default().fg(FG)),
        ])]
    }

    /// Over the message box of a group, before a message goes: that it waits here, who else
    /// reads it, or that it asks nobody.
    fn group_says(&self, topic: &Topic, view: &vendetta_kit::group::GroupView) -> Option<String> {
        use vendetta_kit::group;
        let written =
            !self.composer.text().trim().is_empty() || !self.composer.attachments().is_empty();
        let nobody = || {
            let replied = self.composer.reply_to.as_ref();
            let replied = replied.and_then(|(id, _)| {
                let is_it = |m: &&vendetta_kit::models::Message| {
                    m.id == *id || m.row.as_deref() == Some(id)
                };
                self.model.chat.drawn(&topic.id).iter().find(is_it)
            });
            group::asks_nobody(topic.group_chat.as_ref()?, self.composer.text(), replied)
                .then(|| group::ASKS_NOBODY.to_owned())
        };
        let nobody = (written && !view.closed && !self.composer.mention_open())
            .then(nobody)
            .flatten();
        let says = [view.note.clone(), view.read_by.clone(), nobody];
        let says: Vec<String> = says.into_iter().flatten().collect();
        (!says.is_empty()).then(|| says.join(" "))
    }

    /// The chat's queue above the message box, three rows at most: a
    /// paused queue first, then what waits, then how many more, with the
    /// key that opens it.
    pub(super) fn queue_lines(&self, topic: &str) -> Vec<Line<'static>> {
        let Some(queue) = self.model.chat.state.queues.get(topic) else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        if queue.paused {
            lines.push(Line::styled(
                "Queue paused · Q to resume",
                Style::default().fg(YELLOW),
            ));
        }
        let left = 3 - lines.len();
        let room = left - usize::from(queue.items.len() > left);
        for item in queue.items.iter().take(room) {
            let text = queue::shown(&item.text);
            let (state, color) = match item.unconfirmed {
                Some(true) => ("Not confirmed", YELLOW),
                _ => ("Queued", MUTED),
            };
            lines.push(Line::styled(
                format!("{state} · {}", crate::dialog::one_line(&text)),
                Style::default().fg(color),
            ));
        }
        if queue.items.len() > room {
            let more = queue.items.len() - room;
            lines.push(Line::styled(
                format!("+{more} more queued · Q opens the queue"),
                Style::default().fg(MUTED),
            ));
        }
        lines
    }

    /// A new agent's start under its chat, as the apps' card: what it is doing
    /// and how far that is, or why it failed, with the key that tries again.
    fn start_lines(&self, topic: &Topic, now: i64) -> Vec<Line<'static>> {
        let Some(start) = &topic.start else {
            return Vec::new();
        };
        let view = vendetta_kit::start::start_view(start, now);
        let tone = match view.tone.as_str() {
            "error" => crate::dialog::RED,
            "attention" => YELLOW,
            _ => FG,
        };
        let mut title = vec![Span::styled(view.title, Style::default().fg(tone))];
        if view.retry
            && let Some(key) = self.keys.label(ChatAction::RetryHistory)
        {
            title.push(Span::styled(
                format!("  {key} Retry"),
                Style::default().fg(MUTED),
            ));
        }
        let detail = view
            .detail
            .map(|detail| Line::styled(detail, Style::default().fg(MUTED)));
        std::iter::once(Line::from(title)).chain(detail).collect()
    }

    pub(super) fn header(&self, topic: &Topic, icons: &IconSet, now: i64) -> Line<'static> {
        let state = list::shown(self.model.state_of(topic));
        let glyph = state.map_or(icons.get(Icon::Exited), |s| s.icon(icons));
        let mut spans = vec![
            Span::styled(
                format!("{glyph} "),
                Style::default().fg(crate::plugin_page::state_color(state)),
            ),
            Span::styled(
                topic.title.clone(),
                Style::default().fg(FG).add_modifier(Modifier::BOLD),
            ),
        ];
        let unreachable = self.model.unreachable(topic).is_some();
        let interrupting = self.model.interrupting(&topic.id);
        let group = self.model.group_view(&topic.id);
        let doing = match list::doing(topic, unreachable, now) {
            // Until Vendetta answers the interrupt, as the apps' Stop reads.
            Some(_) if interrupting && topic.state == AgentState::Running => "Stopping…".into(),
            doing => doing.unwrap_or_else(|| topic.state.label().to_owned()),
        };
        if let Some(view) = group {
            let who = view.members.iter().map(|it| it.name.as_str());
            let who = vendetta_kit::group::title_of(&who.collect::<Vec<_>>());
            let stop = match view.stops && !interrupting {
                true => "  Ctrl+X stop",
                false => "",
            };
            let says = format!("  {doing}{stop}  {who}");
            spans.push(Span::styled(says, Style::default().fg(MUTED)));
            return Line::from(spans);
        }
        spans.push(Span::styled(
            format!("  {doing}"),
            Style::default().fg(MUTED),
        ));
        // What it runs in the background, whatever it is doing, and the key that lists it.
        if !unreachable && (topic.running_jobs > 0 || topic.background_jobs.is_some()) {
            let key = self.keys.label(ChatAction::Jobs).unwrap_or_default();
            let words = match topic.background_jobs {
                Some(_) => format!("  {key} jobs"),
                None => {
                    let jobs = vendetta_kit::agent_jobs::jobs_label(topic.running_jobs);
                    format!("  {jobs} · {key}")
                }
            };
            spans.push(Span::styled(words, Style::default().fg(MUTED)));
        }
        // Where it runs: its project, then its worker.
        let project = topic
            .group
            .as_ref()
            .and_then(|id| self.model.chat.state.groups.get(id))
            .map(|group| group.title());
        // The worker by its icon and name; a tag standing in for the icon is its name.
        let at = self.model.place(topic);
        let mark = self.model.mark(&at, icons);
        let worker = at.host.map(|name| match mark {
            Some(glyph) => format!("{glyph} {name}"),
            None => name,
        });
        let place: Vec<&str> = [project.as_deref(), worker.as_deref()]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect();
        if !place.is_empty() {
            spans.push(Span::styled(
                format!("  {}", place.join(" · ")),
                Style::default().fg(MUTED),
            ));
        }
        if let Some(shared) = &topic.shared {
            spans.push(Span::styled(
                format!("  Shared by {}", shared.by),
                Style::default().fg(MUTED),
            ));
        }
        if topic.state == AgentState::Running
            && !unreachable
            && topic.shared.is_none()
            && !interrupting
        {
            spans.push(Span::styled("  Ctrl+X stop", Style::default().fg(MUTED)));
        }
        Line::from(spans)
    }

    pub(super) fn draw_transcript(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        topic: &Topic,
        now: i64,
    ) {
        self.height = area.height as usize;
        self.transcript_area = area;
        let was_scrolled = !self.at_bottom();
        let fresh = self.drawn.as_ref().is_some_and(|d| {
            d.topic == topic.id
                && d.width == area.width
                && d.generation == self.generation
                && d.transcript.changes_at.is_none_or(|at| now < at)
        });
        if !fresh {
            self.model.draw_live();
            let logged = self.model.is_logged(&topic.id);
            let scroll = self.model.ui(&topic.id).view.scroll;
            let held = logged.then(|| self.held_line(&topic.id, scroll)).flatten();
            let window = self.model.ui(&topic.id).window;
            let finding = self.find.is_some();
            // What a group is at stands over its message box.
            let is_working = topic.state == AgentState::Running && topic.group_chat.is_none();
            let options = vendetta_kit::rows::RowsOptions {
                // Finding shows every message held, as the apps.
                rows: if finding { usize::MAX } else { window },
                show_thinking: false,
                show_tool_calls: true,
                show_live_diffs: self.show_live_diffs,
                running: is_working,
                mode: vendetta_kit::transcript::ViewMode::All,
            };
            let messages = self.model.chat.drawn(&topic.id);
            let earlier = vendetta_kit::rows::window_start(messages, &options) > 0;
            let rows = vendetta_kit::rows::chat_rows(messages, &options);
            let lines = self.model.chat.logged(Some(&topic.id));
            let lines = lines.map(|drawn| drawn.lines(&rows)).unwrap_or_default();
            let mut view = self
                .model
                .chats
                .get(&topic.id)
                .map(|ui| ui.view.clone())
                .unwrap_or_default();
            view.always_key = self.keys.label(ChatAction::AlwaysAllow);
            view.shared = topic
                .shared
                .as_ref()
                .map(|s| s.state == vendetta_app_wire::PeerState::Linked);
            view.read_only = self.model.unreachable(topic).is_some();
            view.turn_started_ms = topic.turn_started_ms;
            view.compacting_ms = list::compacting(topic).filter(|_| !view.read_only);
            view.seen_running_ms = (topic.state == AgentState::Running)
                .then(|| *self.running_seen.entry(topic.id.clone()).or_insert(now));
            if topic.state != AgentState::Running {
                self.running_seen.remove(&topic.id);
            }
            view.agent = Some(topic.title.clone());
            view.group = topic.group_chat.clone();
            let asks = self.model.group_view(&topic.id).map(|it| it.asks);
            view.asks = asks.unwrap_or_default();
            view.member_cards = self.model.member_cards(&view.asks);
            view.actions_key = self.keys.label(ChatAction::MessageActions);
            view.cap = self.chat_width;
            view.graphics = self.images.enabled();
            view.images = self.images.blobs();
            let running = options.running;
            let built = transcript::drawn(messages, &rows, &lines, &view, area.width, now, running);
            self.keep_line(&topic.id, held, &built);
            let wanted = built.wanted.clone();
            self.drawn = Some(Drawn {
                topic: topic.id.clone(),
                width: area.width,
                generation: self.generation,
                transcript: built,
                earlier,
                seen: 0..0,
            });
            self.want_previews(wanted);
        }
        // Its rows are followed only once it is drawn.
        if self.model.log.live.name.is_some() {
            self.see_log();
        }
        if self.reveal.is_some() {
            self.reveal_drawn(&topic.id);
            // Built again with the match selected.
            return self.draw_transcript(frame, area, topic, now);
        }
        let earlier = self.drawn.as_ref().is_some_and(|drawn| drawn.earlier);
        let older = self.model.has_older(&topic.id);
        let logged = self.model.is_logged(&topic.id);
        let history = topic.lacks.filter(|_| !logged);
        // Asked for as it opens, or once the link is back.
        let bare = older && self.model.chat.drawn(&topic.id).is_empty();
        // A history being read, or not read, says so alone below.
        let note = ((earlier || older) && !(bare && history.is_some())).then(|| {
            if !earlier && self.model.log.live.older == Some(Older::Refused) {
                "Earlier messages couldn't be read. PgUp tries again"
            } else if bare {
                "Loading messages…"
            } else if self.model.loading_older(&topic.id) {
                "Loading earlier messages…"
            } else {
                "PgUp for earlier messages"
            }
        });
        let (empty, above) = match logged {
            true => self.live_notes(topic, area.width, now),
            false => {
                let empty = (!older).then(|| self.empty_note(topic)).flatten();
                (empty, self.lacks_note(topic).into_iter().collect())
            }
        };
        let new = self.model.chat.unread(Some(&topic.id));
        self.paint(frame, area, &topic.id, empty, note, above, new);
        // At the end without a key, as in a window enlarged until everything fits: looked at anew,
        // what is unread there is read.
        if was_scrolled && self.at_bottom() {
            self.looked = false;
        }
    }

    /// Paints the lines built of the chat `key` as far as they are scrolled: `empty` where there
    /// are none, `older` over the first, `above` over all, and below, while scrolled, how many
    /// are `new`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        key: &str,
        empty: Option<(String, String)>,
        older: Option<&'static str>,
        above: Vec<Line<'static>>,
        new: usize,
    ) {
        let Some(drawn) = &self.drawn else {
            return;
        };
        let lines = &drawn.transcript.lines;
        let height = area.height as usize;
        // The notes above take lines: scrolled past the top by as many, the first shows below them.
        self.notes = above.len() + usize::from(older.is_some());
        let top = (lines.len() + self.notes).saturating_sub(height);
        let view = self.model.chats.get_mut(key).map(|ui| &mut ui.view);
        let scroll = view.map_or(0, |view| {
            // In a window enlarged until everything fits, the end is what shows.
            if top == 0 && !lines.is_empty() && std::mem::take(&mut view.scroll) > 0 {
                // The owner comes to the end by this too.
                self.looked = false;
            }
            view.scroll.min(top)
        });
        let end = lines.len().saturating_sub(scroll);
        let start = end.saturating_sub(height);
        if lines.is_empty()
            && let Some((title, words)) = empty
        {
            let top = area.height.saturating_sub(2) / 3;
            frame.render_widget(
                Paragraph::new(vec![
                    Line::styled(title, Style::default().fg(FG).add_modifier(Modifier::BOLD)),
                    Line::styled(words, Style::default().fg(MUTED)),
                ])
                .alignment(ratatui::layout::Alignment::Center),
                Rect {
                    y: area.y + top,
                    height: area.height - top,
                    ..area
                },
            );
            return;
        }
        let mut shown: Vec<Line> = lines[start..end].to_vec();
        // Which transcript line each shown one is: none for a note.
        let mut origin: Vec<Option<usize>> = (start..end).map(Some).collect();
        let mut note_above = |shown: &mut Vec<Line>, line: Line<'static>| {
            // The transcript makes room, never another note.
            if shown.len() >= height
                && let Some(at) = origin.iter().position(Option::is_some)
            {
                shown.remove(at);
                origin.remove(at);
            }
            shown.insert(0, line);
            origin.insert(0, None);
        };
        if let Some(note) = older.filter(|_| start == 0) {
            note_above(&mut shown, Line::styled(note, Style::default().fg(MUTED)));
        }
        for note in above.into_iter().rev() {
            note_above(&mut shown, note);
        }
        frame.render_widget(Paragraph::new(shown), area);
        hyperlinks(frame.buffer_mut(), area, &origin, &drawn.transcript.links);
        // The marker below covers the last line while scrolled.
        let first = origin.iter().flatten().next().copied().unwrap_or(end);
        let last = end.saturating_sub(usize::from(scroll > 0)).max(first);
        if let Some(drawn) = &mut self.drawn {
            drawn.seen = first..last;
        }
        self.watch_card();
        if scroll > 0 {
            let below = Rect {
                y: area.y + area.height.saturating_sub(1),
                height: 1,
                ..area
            };
            frame.render_widget(Clear, below);
            // What arrived since it was last read, as the apps' jump badge.
            let what = match new {
                0 => "↓ Newest".to_owned(),
                1 => "↓ 1 new".to_owned(),
                count => format!("↓ {count} new"),
            };
            let words = match self.keys.label(ChatAction::Bottom) {
                Some(key) => format!("{what} · {key}"),
                None => what,
            };
            frame.render_widget(
                Paragraph::new(Line::styled(words, Style::default().fg(YELLOW)))
                    .alignment(Alignment::Right),
                below,
            );
        }
    }

    /// Above the transcript of a chat the message log has nothing of, or
    /// without an agent: never an empty chat.
    pub(super) fn lacks_note(&self, topic: &Topic) -> Option<Line<'static>> {
        match topic.lacks? {
            TopicLacks::Loading => {
                Some(Line::styled("Loading history…", Style::default().fg(MUTED)))
            }
            TopicLacks::Unsaved => Some(Line::styled(
                "This chat's history isn't saved yet",
                Style::default().fg(YELLOW),
            )),
            TopicLacks::Away => {
                let name = topic.worker.as_ref().map(|worker| worker.name.as_str());
                let name = name.unwrap_or("its computer");
                Some(Line::styled(
                    format!("This chat's history can't be known while {name} is away"),
                    Style::default().fg(YELLOW),
                ))
            }
            TopicLacks::Missing => Some(Line::styled(
                "History not found",
                Style::default().fg(YELLOW),
            )),
            TopicLacks::Unreadable => Some(Line::styled(
                "This chat's history can't be read",
                Style::default().fg(YELLOW),
            )),
            TopicLacks::Unconnected => Some(Line::styled(
                "Not connected to its agent",
                Style::default().fg(YELLOW),
            )),
        }
    }

    fn is_group(&self, topic: &str) -> bool {
        self.model
            .topic(topic)
            .is_some_and(|it| it.group_chat.is_some())
    }

    pub(super) fn draw_dialog(&self, frame: &mut Frame, dialog: &Dialog) {
        let (title, body, danger) = match dialog {
            Dialog::Queue(queue) => return queue.draw(frame, &self.model),
            Dialog::Attach { input, matches } => {
                let mut body = format!("{input}▏\n");
                for name in matches.iter().take(attaching::PROMPT_ROWS) {
                    body.push_str(&format!("  {name}\n"));
                }
                if matches.len() > attaching::PROMPT_ROWS {
                    body.push_str(&format!(
                        "  +{} more\n",
                        matches.len() - attaching::PROMPT_ROWS
                    ));
                }
                body.push_str("\nTab complete · Enter attach · Esc cancel");
                let inner = crate::dialog::modal(frame, "Attach a file", 72, 14);
                frame.render_widget(
                    Paragraph::new(body)
                        .style(Style::default().fg(FG))
                        .wrap(Wrap { trim: false }),
                    inner,
                );
                return;
            }
            Dialog::Picture { input, .. } => (
                "Change picture",
                format!(
                    "{input}▏\n\nAn emoji, or a JPEG, PNG, or WebP's path (square, at most 1024 px a side and 512 KiB). Empty removes the picture.\n\nEnter save · Esc cancel"
                ),
                false,
            ),
            Dialog::Agents(agents) => return agents.draw(frame, &self.model),
            Dialog::NewGroup(group) => return group.draw(frame, &self.model),
            Dialog::Managers(managers) => {
                managers.draw(frame, &self.model);
                return;
            }
            Dialog::Hosts(picker) => ("Connect to", picker.body(&self.place()), false),
            Dialog::Snooze(picker) => ("Snooze", picker.body(), false),
            Dialog::Move(dialog) => {
                let in_turn = self.model.topic(&dialog.topic).is_some_and(|t| {
                    super::chat_move::in_turn(t, self.model.unreachable(t).is_some())
                });
                let lines = dialog.body(in_turn);
                let screen = frame.area();
                let width = crate::dialog::width_for(screen.width, 64);
                let paragraph = Paragraph::new(lines).wrap(Wrap { trim: true });
                let height = (paragraph.line_count(width.saturating_sub(2).max(1)) as u16 + 2)
                    .min(screen.height);
                let inner = crate::dialog::modal(frame, "Move to another computer", width, height);
                frame.render_widget(paragraph, inner);
                return;
            }
            Dialog::Jobs(view) => {
                let topic = self.model.topic(&view.topic);
                view.draw(frame, topic, now_ms());
                return;
            }
            Dialog::Usage(view) => {
                let info = self.model.infos.get(&view.topic);
                let topic = self.model.topic(&view.topic);
                let title = topic.map(|t| t.title.clone()).unwrap_or_default();
                let choices = self.usage_choices(&view.topic);
                let lines = view.lines(
                    info.and_then(|i| i.read.as_ref()),
                    info.and_then(|i| i.error.as_deref()),
                    choices.as_ref().map(|(c, _)| c),
                    &self.usage_logins(&view.topic),
                    now_ms(),
                );
                super::usage::UsageDialog::draw(frame, &title, lines);
                return;
            }
            Dialog::DenyWords {
                title,
                prompt,
                action,
                words,
                ..
            } => {
                let width = 64.min(frame.area().width);
                let inner_w = usize::from(width.saturating_sub(4)).max(1);
                let typed = format!("{words}▏");
                let footer = format!(
                    "Enter {} · empty sends without words · Esc cancel",
                    action.to_lowercase()
                );
                let prompt_rows = rows_wrapped(prompt, inner_w) as u16;
                let footer_rows = rows_wrapped(&footer, inner_w) as u16;
                let typed_rows = rows_wrapped(&typed, inner_w) as u16;
                let fixed = prompt_rows + 1 + 1 + footer_rows;
                let max_h = frame.area().height.max(4);
                let height = (fixed + typed_rows + 2).min(max_h);
                let inner = crate::dialog::modal(frame, title, width, height);
                let words_h = inner.height.saturating_sub(fixed).max(1);
                let scroll = typed_rows.saturating_sub(words_h);
                frame.render_widget(
                    Paragraph::new(prompt.as_str())
                        .style(Style::default().fg(MUTED))
                        .wrap(Wrap { trim: false }),
                    Rect {
                        height: prompt_rows.min(inner.height),
                        ..inner
                    },
                );
                let words_y = inner.y + (prompt_rows + 1).min(inner.height);
                let words_area = Rect {
                    y: words_y,
                    height: words_h.min(inner.y + inner.height - words_y),
                    ..inner
                };
                frame.render_widget(
                    Paragraph::new(typed)
                        .style(Style::default().fg(FG))
                        .wrap(Wrap { trim: false })
                        .scroll((scroll, 0)),
                    words_area,
                );
                let footer_y = (inner.y + inner.height).saturating_sub(footer_rows);
                if footer_y >= words_area.y + words_area.height {
                    frame.render_widget(
                        Paragraph::new(footer)
                            .style(Style::default().fg(MUTED))
                            .wrap(Wrap { trim: false }),
                        Rect {
                            y: footer_y,
                            height: footer_rows.min(inner.y + inner.height - footer_y),
                            ..inner
                        },
                    );
                }
                return;
            }
            Dialog::Rename { topic, name } if self.is_group(topic) => (
                "Rename group",
                format!("{name}▏\n\nEvery app shows this name.\n\nEnter rename · Esc cancel"),
                false,
            ),
            Dialog::Rename { name, .. } => (
                "Rename",
                format!("{name}▏\n\nEnter rename · an empty name restores its own · Esc cancel"),
                false,
            ),
            Dialog::Delete { topics } => {
                let names: Vec<String> = topics
                    .iter()
                    .filter_map(|t| self.model.topic(t))
                    .map(|t| t.title.clone())
                    .collect();
                let is_one = matches!(&topics[..], [topic] if self.is_group(topic));
                let goes = if is_one {
                    vendetta_kit::group::DELETING.to_owned()
                } else {
                    let agents =
                        "Its agent stops once idle and its conversation goes; its files stay.";
                    match topics.iter().any(|topic| self.is_group(topic)) {
                        true => format!("{agents} Of a group: {}", vendetta_kit::group::DELETING),
                        false => agents.to_owned(),
                    }
                };
                (
                    "Delete",
                    format!(
                        "Delete {}? {goes}\n\nEnter or y delete · Esc cancel",
                        names.join(", ")
                    ),
                    true,
                )
            }
            Dialog::Press {
                reading, always, ..
            } => {
                let verb = if *always { "always allow" } else { "allow" };
                return reading.draw(frame, |read| {
                    let next = if read {
                        ("Enter".to_owned(), verb)
                    } else {
                        ("↓".to_owned(), "more")
                    };
                    crate::dialog::hints(&[next, ("Esc".to_owned(), "cancel")])
                });
            }
            Dialog::Confirm { title, body, .. } => (
                title.as_str(),
                format!("{body}\n\nEnter or y confirm · Esc cancel"),
                true,
            ),
            Dialog::Stop { topic } => {
                let name = self
                    .model
                    .topic(topic)
                    .map(|t| t.title.clone())
                    .unwrap_or_default();
                let force = self
                    .model
                    .topic(topic)
                    .and_then(|t| t.stopping_ms)
                    .is_some();
                (
                    if force { "Force stop" } else { "Stop" },
                    format!(
                        "{} {name}? Its conversation stays and can be resumed.\n\nEnter or y {} · Esc cancel",
                        if force { "Force stop" } else { "Stop" },
                        if force { "force stop" } else { "stop" }
                    ),
                    true,
                )
            }
        };
        // As tall as its words, wrapped inside the frame and its padding.
        let width = 64.min(frame.area().width);
        let height = rows_wrapped(&body, usize::from(width.saturating_sub(4))) as u16 + 2;
        let inner = if danger {
            crate::dialog::modal_colored(frame, title, width, height, RED)
        } else {
            crate::dialog::modal(frame, title, width, height)
        };
        frame.render_widget(
            Paragraph::new(body)
                .style(Style::default().fg(FG))
                .wrap(Wrap { trim: false }),
            inner,
        );
    }
}

/// Words where no chat is open.
pub(super) fn draw_note(frame: &mut Frame, area: Rect, title: &str, hint: &str) {
    let lines = vec![
        Line::styled(
            title.to_owned(),
            Style::default().fg(FG).add_modifier(Modifier::BOLD),
        ),
        Line::default(),
        Line::styled(hint.to_owned(), Style::default().fg(MUTED)),
    ];
    let top = area.height.saturating_sub(lines.len() as u16) / 3;
    frame.render_widget(
        Paragraph::new(lines)
            .alignment(ratatui::layout::Alignment::Center)
            .wrap(Wrap { trim: true }),
        Rect {
            y: area.y + top,
            height: area.height - top,
            ..area
        },
    );
}

/// How many rows `text` takes wrapped at word boundaries to `width` columns.
pub(in crate::chat) fn rows_wrapped(text: &str, width: usize) -> usize {
    let width = width.max(1);
    text.split('\n')
        .map(|line| {
            let mut rows = 1;
            let mut used = 0;
            for word in line.split(' ') {
                let w = word.width();
                let needed = if used == 0 { w } else { used + 1 + w };
                if needed <= width || used == 0 {
                    used = needed;
                } else {
                    rows += 1;
                    used = w;
                }
                while used > width {
                    rows += 1;
                    used -= width;
                }
            }
            rows
        })
        .sum()
}

/// Hints, `·`-separated, that fit in `width` columns: whole ones from the
/// start, and the last (`? keys`) kept while any other fits beside it.
pub(in crate::chat) fn fit_hints(hints: &str, width: usize) -> String {
    use unicode_width::UnicodeWidthStr;
    if hints.width() <= width {
        return hints.to_owned();
    }
    let parts: Vec<&str> = hints.split(" · ").collect();
    let Some((last, rest)) = parts.split_last() else {
        return String::new();
    };
    let mut kept: Vec<&str> = Vec::new();
    for part in rest {
        let mut next = kept.clone();
        next.push(part);
        next.push(last);
        if next.join(" · ").width() > width {
            break;
        }
        kept.push(part);
    }
    if kept.is_empty() {
        return if last.width() <= width {
            (*last).to_owned()
        } else {
            String::new()
        };
    }
    kept.push(last);
    kept.join(" · ")
}
