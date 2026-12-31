//! All chats (`A`) on `ChatView`: every chat of the message log in place of the list, and one of
//! them beside it to read, drawn and read with the open chat's own tools.
use super::model::Name;
use super::transcript::{self, day};
use super::{ChatAction, ChatView, Drawn, Focus, Outcome, list};
use crate::dialog::{FG, MUTED, YELLOW};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    prelude::*,
    widgets::{List, ListState, Paragraph, Wrap},
};
use std::borrow::Cow;
use vendetta_kit::chat::named;
use vendetta_kit::log_says::{Listed, LogNotice};
use vendetta_kit::models::{Message, Topic};
use vendetta_kit::rows::RowsOptions;
use vendetta_ui_common::icons::IconSet;

/// A chat's lines in the list: its title, and where it ran.
const LINES: usize = 2;

/// A time in words, as in "as of today 14:00".
pub(super) fn moment(ts: i64, now: i64) -> String {
    use chrono::{Datelike, TimeZone};
    let local = |ts| chrono::Local.timestamp_millis_opt(ts).single();
    let (Some(at), Some(today)) = (local(ts), local(now)) else {
        return String::new();
    };
    let format = match day(now) - day(ts) {
        0 => "today %H:%M",
        1 => "yesterday %H:%M",
        _ if at.year() == today.year() => "%a %-d %b %H:%M",
        _ => "%a %-d %b %Y %H:%M",
    };
    at.format(format).to_string()
}

fn muted(words: impl Into<Cow<'static, str>>) -> Line<'static> {
    Line::styled(words, Style::default().fg(MUTED))
}

impl ChatView {
    /// What `Model::chats` keeps the view of the chat on screen under: All chats' open one, else
    /// the open chat's topic.
    pub(super) fn reading(&self) -> Option<String> {
        match self.model.log.shown {
            true => self.model.log.key(),
            false => self.model.open.clone(),
        }
    }

    /// The messages of the chat on screen.
    pub(super) fn held(&self) -> &[Message] {
        match (self.model.log.shown, &self.model.open) {
            (true, _) => &self.model.log.messages,
            (false, Some(topic)) => self.model.chat.drawn(topic),
            (false, None) => &[],
        }
    }

    /// A message of the chat on screen, as it shows it.
    pub(super) fn held_message(&self, id: &str) -> Option<Message> {
        match (self.model.log.shown, &self.model.open) {
            (true, _) => named(id, |id| self.model.log.messages.iter().find(|m| m.id == id)),
            (false, topic) => (self.model.chat.shown(Some(topic.as_deref()?), id))
                .or_else(|| self.member_card(id)),
        }
    }

    /// The name of the chat on screen.
    pub(super) fn held_title(&self) -> Option<String> {
        if !self.model.log.shown {
            return self.open().map(|topic| topic.title.clone());
        }
        let (worker, chat) = self.model.log.open.as_ref()?;
        let title = self.model.log.book.chat(worker, chat)?.chat.title;
        Some(vendetta_kit::log_says::titled(title))
    }

    /// Lists all chats in the list's place.
    pub(super) fn show_saved(&mut self) {
        self.model.log.shown = true;
        self.model.log.list = None;
        self.reset_reading();
    }

    /// Back to the app's own chats.
    pub(super) fn leave_saved(&mut self) {
        if self.model.log.shown {
            self.close_saved();
            self.model.log.shown = false;
        }
    }

    fn reset_reading(&mut self) {
        (self.find, self.menu, self.reveal) = (None, None, None);
        self.drawn = None;
        self.focus = Focus::List;
    }

    fn close_saved(&mut self) {
        if let Some(key) = self.model.log.key() {
            self.model.chats.remove(&key);
        }
        let open = self.model.log.open.take();
        // The open chat may be of the same rows.
        if let Some((worker, chat)) =
            open.filter(|open| self.model.log.live.name.as_ref() != Some(open))
        {
            self.model.log.book.close(&worker, &chat);
        }
        self.model.log.messages.clear();
        self.model.log.end = None;
        self.model.log.older = false;
        self.reset_reading();
    }

    /// Opens the `at`th chat of the list.
    fn open_saved(&mut self, at: usize) {
        let Some(chat) = self.model.log_list().chats.get(at) else {
            return;
        };
        let name: Name = (chat.worker.clone(), chat.id.clone());
        self.model.log.selected = at;
        if self.model.log.open.as_ref() != Some(&name) {
            self.close_saved();
            self.model.log.book.open(&name.0, &name.1);
            self.model.log.open = Some(name);
            self.model.log_ask();
        }
        self.focus = Focus::Chat;
    }

    /// The app's chat of the open one's conversation, while the app has it.
    fn live(&self) -> Option<&Topic> {
        let (worker, chat) = self.model.log.open.as_ref()?;
        let name = self.model.log.book.chat(worker, chat)?.chat.fleet_key?;
        let mut topics = self.model.chat.state.topics.values();
        topics.find(|topic| topic.fleet_key.as_ref() == Some(&name))
    }

    /// Asks for messages before those here.
    pub(super) fn older_saved(&mut self) {
        let Some((worker, chat)) = self.model.log.open.clone() else {
            return;
        };
        if self.model.online() && self.model.log.book.stand(&worker, &chat).more {
            self.model.log.older = true;
            self.model.log.book.older(&worker, &chat);
            self.model.log_ask();
        }
    }

    // MARK: Keys

    pub(super) fn search_saved(&mut self, edit: impl FnOnce(&mut String)) {
        edit(&mut self.model.log.query);
        self.model.log.list = None;
        self.model.log.selected = 0;
    }

    pub(super) fn saved_search_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.focus = Focus::List;
                self.search_saved(String::clear);
            }
            KeyCode::Enter => self.focus = Focus::List,
            KeyCode::Down => {
                self.focus = Focus::List;
                self.move_selection(1);
            }
            KeyCode::Backspace => self.search_saved(|query| {
                query.pop();
            }),
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.search_saved(String::clear);
            }
            KeyCode::Char(c) if crate::keys::plain(&key) => {
                self.search_saved(|query| query.push(c));
            }
            _ => {}
        }
    }

    /// Keys in All chats: what acts on a chat of the app's own does nothing here.
    pub(super) fn saved_key(&mut self, key: KeyEvent, page: Option<char>) -> Outcome {
        use ChatAction as A;
        let Some(action) = self.keys.action(key, false) else {
            match (self.focus, key.code) {
                (Focus::List, KeyCode::Right) => self.open_saved(self.model.log.selected),
                (Focus::Chat, KeyCode::Left) => self.focus = Focus::List,
                _ => {}
            }
            return Outcome::Stay;
        };
        match action {
            A::AllChats => self.leave_saved(),
            A::CloseChat | A::Back => {
                if self.model.log.open.is_some() {
                    self.close_saved();
                } else if !self.model.log.query.is_empty() {
                    self.search_saved(String::clear);
                } else {
                    self.leave_saved();
                }
            }
            A::Row(digit) => {
                if let Some(at) = list::row_index(page, char::from(b'0' + digit)) {
                    self.open_saved(at);
                }
            }
            A::ListPage(letter) => self.page = Some(letter),
            A::FocusComposer if self.focus != Focus::Chat => {
                self.open_saved(self.model.log.selected);
            }
            A::FocusComposer if self.toggle_selected() => {}
            A::FocusComposer => match self.live().map(|topic| topic.id.clone()) {
                Some(topic) => self.open_chat(&topic),
                None => {
                    self.model.toast = Some(("This chat is only here to read.".into(), false));
                }
            },
            A::RetryHistory => {
                if let Some((worker, chat)) = self.model.log.open.clone() {
                    self.model.log.book.open(&worker, &chat);
                }
                self.model.log.book.refresh();
                self.model.log_relist();
                self.model.log_ask();
            }
            A::Chats => {
                self.leave_saved();
                return self.act(action);
            }
            A::MessageActions | A::CopyMessage | A::FindInChat if self.model.log.open.is_some() => {
                return self.act(action);
            }
            _ if action.moves()
                || matches!(
                    action,
                    A::SearchChats
                        | A::Master
                        | A::TalkToMaster
                        | A::NextWaiting
                        | A::PreviousWaiting
                        | A::History
                        | A::Overview
                        | A::Tasks
                        | A::Calendar
                        | A::Schedules
                        | A::GoToPage
                        | A::Switcher
                        | A::ToggleView
                        | A::Connect
                        | A::CheatSheet
                ) =>
            {
                return self.act(action);
            }
            _ => {}
        }
        Outcome::Stay
    }

    /// The footer's keys in All chats, most needed first.
    pub(super) fn saved_hints(&self) -> String {
        use ChatAction as A;
        let keys = &self.keys;
        let hints = match self.focus {
            Focus::Chat => vec![
                (keys.label(A::CloseChat), "close"),
                (keys.pair(A::SelectPrevious, A::SelectNext), "select"),
                (keys.pair(A::ScrollUp, A::ScrollDown), "scroll"),
                (keys.label(A::FindInChat), "find"),
                (keys.label(A::MessageActions), "actions"),
                (keys.label(A::AllChats), "your chats"),
                (keys.label(A::CheatSheet), "keys"),
            ],
            _ => vec![
                (Some("1–9".to_owned()), "open"),
                (keys.label(A::SearchChats), "search"),
                (keys.label(A::AllChats), "your chats"),
                (keys.label(A::Connect), "another computer"),
                (keys.label(A::CheatSheet), "keys"),
            ],
        };
        let hints = hints.into_iter();
        let hints = hints.filter_map(|(key, what)| Some(format!("{} {what}", key?)));
        hints.collect::<Vec<_>>().join(" · ")
    }

    // MARK: Drawing

    /// The owner sees All chats, or the open chat from the log: what it lacks is asked for.
    pub(super) fn see_log(&mut self) {
        self.model.log.seen = true;
        self.model.log_ask();
        self.flush();
    }

    /// A notice's words, with the key that tries again, in lines of `width`.
    pub(super) fn notice(&self, notice: &LogNotice, width: u16) -> Vec<Line<'static>> {
        let mut words = notice.untapped().to_owned();
        if notice.loading {
            words.push('…');
        }
        let color = if notice.again { YELLOW } else { MUTED };
        let mut spans = vec![Span::styled(words, Style::default().fg(color))];
        let retry = self.keys.label(ChatAction::RetryHistory);
        if let Some(key) = retry.filter(|_| notice.again) {
            let retry = format!("  {key} Retry");
            spans.push(Span::styled(retry, Style::default().fg(MUTED)));
        }
        super::markdown::wrap(&spans, width.into(), Vec::new(), Vec::new())
    }

    /// A notice in place of a chat's messages: its words, and what helps.
    pub(super) fn instead(&self, notice: &LogNotice) -> (String, String) {
        let retry = notice.again.then(|| self.retry_label());
        let retry = retry.map(|key| format!("{key} tries again."));
        let words = if notice.loading { "…" } else { "" };
        let title = format!("{}{words}", notice.untapped());
        (title, notice.hint.clone().or(retry).unwrap_or_default())
    }

    pub(super) fn draw_saved_list(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        icons: &IconSet,
        now: i64,
    ) {
        let list = self.model.log_list();
        let (above, instead) = (list.above.clone(), list.instead.clone());
        if let Some(instead) = instead {
            let hint = muted(instead.hint.clone().unwrap_or_default());
            let mut lines = self.notice(&instead, area.width);
            lines.push(hint);
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), area);
            return;
        }
        let above = above.map(|notice| self.notice(&notice, area.width));
        let above = above.unwrap_or_default();
        let [said, area] =
            Layout::vertical([Constraint::Length(above.len() as u16), Constraint::Min(1)])
                .areas(area);
        frame.render_widget(Paragraph::new(above), said);
        // Only what shows is laid out: there can be thousands.
        let log = &mut self.model.log;
        let rows = (usize::from(area.height) / LINES).max(1);
        log.top = (log.top.min(log.selected)).max((log.selected + 1).saturating_sub(rows));
        let chats = log.list.as_ref().map_or(&[][..], |list| &list.chats);
        let items = (chats.iter().enumerate().skip(log.top).take(rows)).map(|(at, chat)| {
            let key = list::row_key(at);
            let key = key.filter(|key| self.page.is_none_or(|page| key.starts_with(page)));
            let open = (log.open.as_ref())
                .is_some_and(|(worker, id)| *worker == chat.worker && *id == chat.id);
            row(chat, key, open, icons, now, area.width.into())
        });
        let highlight = match self.focus {
            Focus::List => Style::default().bg(crate::dialog::SURFACE),
            _ => Style::default().add_modifier(Modifier::UNDERLINED),
        };
        let widget = List::new(items).highlight_style(highlight);
        let mut state = ListState::default().with_selected(Some(log.selected - log.top));
        frame.render_stateful_widget(widget, area, &mut state);
    }

    pub(super) fn draw_saved_chat(&mut self, frame: &mut Frame, area: Rect, now: i64) {
        let (Some(key), Some((worker, chat))) = (self.model.log.key(), self.model.log.open.clone())
        else {
            let keys = [ChatAction::SearchChats, ChatAction::AllChats];
            let [search, back] = keys.map(|action| self.keys.label(action).unwrap_or_default());
            let hint = format!("1–9 opens a chat · {search} searches them · {back} goes back");
            return super::draw::draw_note(frame, area, "No chat open", &hint);
        };
        let live = self
            .live()
            .map(|topic| match self.model.unreachable(topic) {
                Some(_) => "opens the chat",
                None => "opens the chat, to write",
            });
        let [header, body, foot] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(u16::from(live.is_some())),
        ])
        .areas(area);
        self.height = body.height.into();
        self.transcript_area = body;
        self.build_saved(&key, &worker, &chat, body.width, now);
        if self.reveal.is_some() {
            self.reveal_drawn(&key);
            self.build_saved(&key, &worker, &chat, body.width, now);
        }
        let book = &self.model.log.book;
        let empty = (self.drawn.as_ref()).is_none_or(|drawn| drawn.transcript.lines.is_empty());
        let stand = book.stand(&worker, &chat);
        let as_of = stand.as_of.map(|ts| moment(ts, now)).unwrap_or_default();
        let says = book.says(&worker, &chat, self.model.online(), empty, &as_of);
        let mut title = vec![Span::styled(
            says.title,
            Style::default().fg(FG).add_modifier(Modifier::BOLD),
        )];
        if let Some(about) = &says.chat {
            let place = place(about);
            title.push(Span::styled(
                format!("  {place}"),
                Style::default().fg(MUTED),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(title)), header);
        let above = says.above.iter();
        let above = above.flat_map(|notice| self.notice(notice, body.width));
        let above = above.collect();
        let instead = says.instead.map(|notice| self.instead(&notice));
        let older = stand.more.then_some(match self.model.log.older {
            true => "Loading earlier messages…",
            false => "PgUp for earlier messages",
        });
        if self.model.ui(&key).view.scroll == 0 {
            let end = self.model.log.messages.last().map(|m| m.id.clone());
            self.model.log.end = end;
        }
        let new = self.model.log.unread();
        self.paint(frame, body, &key, instead, older, above, new);
        self.draw_find_and_menu(frame, body);
        if let Some(opens) = live {
            let enter = self.keys.label(ChatAction::FocusComposer);
            let words = format!("{} {opens}", enter.unwrap_or_default());
            frame.render_widget(Paragraph::new(muted(words)), foot);
        }
    }

    /// The open chat's lines, unless they are those drawn last.
    fn build_saved(&mut self, key: &str, worker: &str, chat: &str, width: u16, now: i64) {
        let fresh = self.drawn.as_ref().is_some_and(|drawn| {
            drawn.topic == key && drawn.width == width && drawn.generation == self.generation
        });
        if fresh {
            return;
        }
        let options = RowsOptions {
            rows: usize::MAX,
            show_thinking: false,
            show_tool_calls: true,
            show_live_diffs: self.show_live_diffs,
            running: false,
            mode: vendetta_kit::transcript::ViewMode::All,
        };
        let rows = self.model.log.book.rows(worker, chat);
        let (messages, rows, lines) = vendetta_kit::log_view::draw(worker, &rows, &options);
        self.model.log.messages = messages;
        let mut view = self.model.ui(key).view.clone();
        let held = self.held_line(key, view.scroll);
        view.read_only = true;
        view.agent = self.held_title();
        view.cap = self.chat_width;
        view.graphics = self.images.enabled();
        view.images = self.images.blobs();
        let messages = &self.model.log.messages;
        let built = transcript::drawn(messages, &rows, &lines, &view, width, now, false);
        self.keep_line(key, held, &built);
        let wanted = built.wanted.clone();
        self.drawn = Some(Drawn {
            topic: key.to_owned(),
            width,
            generation: self.generation,
            transcript: built,
            earlier: false,
            seen: 0..0,
        });
        self.want_previews(wanted);
    }

    /// While scrolled up: the message at the foot of what shows, and how far below its top.
    pub(super) fn held_line(&self, key: &str, scroll: usize) -> Option<(String, usize)> {
        let drawn = self.drawn.as_ref().filter(|drawn| drawn.topic == key)?;
        let foot = drawn.transcript.lines.len().checked_sub(scroll)?;
        let mut spans = drawn.transcript.spans.iter().rev();
        let (id, lines) = spans.find(|(_, lines)| scroll > 0 && lines.start < foot)?;
        Some((id.clone(), foot - lines.start))
    }

    /// Scrolls to where `held_line` was: what came below moves nothing the owner reads.
    pub(super) fn keep_line(
        &mut self,
        key: &str,
        held: Option<(String, usize)>,
        built: &transcript::Transcript,
    ) {
        if let Some((id, below)) = held
            && let Some((_, lines)) = built.spans.iter().find(|(span, _)| *span == id)
        {
            let total = built.lines.len();
            self.model.ui(key).view.scroll = total.saturating_sub(lines.start + below);
        }
    }
}

/// Where a chat ran.
fn place(chat: &Listed) -> String {
    let parts: Vec<_> = chat.place.iter().map(|part| part.text.as_str()).collect();
    parts.join(" · ")
}

fn row(
    chat: &Listed,
    key: Option<String>,
    open: bool,
    icons: &IconSet,
    now: i64,
    width: usize,
) -> ratatui::widgets::ListItem<'static> {
    let harness = crate::harnesses::get(&chat.harness);
    let (glyph, color) = icons.harness(harness.as_ref());
    let mut line = Line::from(vec![
        Span::styled(
            format!("{:>2} ", key.unwrap_or_default()),
            Style::default().fg(MUTED),
        ),
        Span::styled(
            format!("{glyph} "),
            Style::default().fg(Color::Rgb(color.0, color.1, color.2)),
        ),
        Span::styled(
            crate::dialog::one_line(&chat.title).into_owned(),
            Style::default().fg(FG),
        ),
    ]);
    if open {
        line = line.style(Style::default().add_modifier(Modifier::BOLD));
    }
    let mut words = place(chat);
    if let Some(ts) = chat.as_of {
        // First, as a long name is cut at its end.
        words = format!("as of {} · {words}", moment(ts, now));
    }
    let age = vendetta_kit::words::ago(chat.ts, now);
    list::chat_item(line, Some(2), Some(words), age, 0, width, true)
}

#[cfg(test)]
pub(super) mod tests;
