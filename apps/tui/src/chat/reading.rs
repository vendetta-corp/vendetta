//! The open chat's reading tools on `ChatView`: a message's actions (`.`),
//! copying it (`C`), reading it in full, and find in the chat (`f`).
use super::actions::{self, Act, Menu};
use super::find::{Find, Found};
use super::reader::{Read, Reader};
use super::{ChatView, Focus, Start};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::widgets::{Clear, Paragraph};
use vendetta_kit::models::{AgentState, Message, Sender};

impl ChatView {
    /// The message `.` and `C` act on: the selected one, else the newest
    /// with text.
    fn target(&self) -> Option<Message> {
        let selected = self
            .model
            .chats
            .get(&self.reading()?)
            .and_then(|ui| ui.view.selected.clone());
        match selected {
            Some(id) => self.held_message(&id),
            None => self
                .held()
                .iter()
                .rev()
                .find(|m| m.from == Sender::Agent && !m.text.trim().is_empty())
                .cloned(),
        }
    }

    pub(super) fn open_menu(&mut self) {
        // A member's place in a group, with no card to show, is no message.
        let selected =
            (self.reading()).and_then(|topic| self.model.chats.get(&topic)?.view.selected.clone());
        let asking = match selected {
            Some(_) => None,
            None => self.asking_message(),
        };
        let message = asking.or_else(|| self.target());
        let id = message.as_ref().map(|message| message.id.clone());
        let Some((id, entries)) = (id.or(selected))
            .map(|id| (id.clone(), self.entries_of(&id, message.as_ref())))
            .filter(|(_, entries)| !entries.is_empty())
        else {
            self.model.toast = Some(("Nothing to act on yet.".into(), false));
            return;
        };
        // Where the menu draws, over the open chat.
        self.focus = Focus::Chat;
        self.menu = Some(Menu {
            entries,
            message: id,
            at: 0,
        });
    }

    /// The menu of what `id` names on screen: a group's own entries first.
    fn entries_of(&self, id: &str, message: Option<&Message>) -> Vec<actions::Entry> {
        let mut entries = self.group_entries(id, message);
        let own = message.map(|message| self.menu_entries(message));
        entries.extend(own.into_iter().flatten());
        entries
    }

    /// What a message's menu offers now: its own entries follow its
    /// delivery, receipt, and the agent's turn.
    fn menu_entries(&self, message: &Message) -> Vec<actions::Entry> {
        let mut entries = actions::entries(message, actions::opens_here());
        // A member's card in a group is no message of the group's to reply to.
        if self.model.log.shown || self.member_card(&message.id).is_some() {
            entries.retain(|entry| entry.act != Act::Reply);
            return entries;
        }
        let topic = self
            .model
            .open
            .as_deref()
            .and_then(|topic| self.model.topic(topic));
        let working =
            topic.is_some_and(|topic| self.model.state_of(topic) == Some(AgentState::Running));
        // A read-only chat's own messages are reading alone: nothing goes from here.
        if topic.is_some_and(|topic| self.model.unreachable(topic).is_some()) {
            return entries;
        }
        let again = self.model.can_send_again(message);
        let twice = message.may_run_twice();
        entries.extend(actions::own_entries(message, working, again, twice));
        entries
    }

    /// Keeps an open menu true to its message as frames change it: its
    /// entries again, the highlighted one kept; closed once the message is
    /// gone, as a discarded or sent one is.
    pub(super) fn refresh_menu(&mut self) {
        let Some(menu) = &self.menu else {
            return;
        };
        let entries = self.entries_of(&menu.message, self.held_message(&menu.message).as_ref());
        if entries.is_empty() {
            self.menu = None;
            return;
        }
        let menu = self.menu.as_mut().expect("open");
        if entries != menu.entries {
            let highlighted = menu.entries.get(menu.at).map(|e| e.label.clone());
            menu.at = highlighted
                .and_then(|label| entries.iter().position(|e| e.label == label))
                .unwrap_or(0);
            menu.entries = entries;
        }
    }

    pub(super) fn copy_message(&mut self) {
        match self.target() {
            Some(message) if !message.text.trim().is_empty() => {
                self.copy(message.text.trim().to_owned());
            }
            _ => self.model.toast = Some(("No text to copy.".into(), false)),
        }
    }

    /// Puts `text` on the terminal's clipboard (OSC 52).
    fn copy(&mut self, text: String) {
        if matches!(self.start, Start::Live(_)) {
            crate::clipboard::copy(&text);
        }
        #[cfg(test)]
        self.copied.push(text);
        self.model.toast = Some(("Copied".into(), false));
    }

    /// Lets the terminal have the mouse, for its own selection, or takes it back.
    fn mouse_to_terminal(&self, terminal: bool) {
        if !matches!(self.start, Start::Live(_)) {
            return;
        }
        let mut out = std::io::stdout();
        let _ = if terminal {
            crossterm::execute!(out, crossterm::event::DisableMouseCapture)
        } else {
            crossterm::execute!(out, crossterm::event::EnableMouseCapture)
        };
    }

    fn run(&mut self, message: &str, act: Act) {
        match act {
            Act::Copy(text) => self.copy(text),
            Act::Open(url) => {
                self.model.toast = Some(match actions::open(&url) {
                    Ok(()) => ("Opening the link…".into(), false),
                    Err(error) => (format!("Couldn't open the link: {error}"), true),
                });
            }
            Act::Read => {
                let Some(found) = self.held_message(message) else {
                    return;
                };
                let writer = (self.open_group())
                    .and_then(|(_, group)| vendetta_kit::group::writer(group, &found));
                let who = match (found.from, writer) {
                    (_, Some(writer)) => writer.name,
                    (Sender::Owner, _) => "You".to_owned(),
                    _ => self.held_title().unwrap_or_else(|| "Agent".to_owned()),
                };
                self.reader = Some(match &found.approval {
                    // An approval's text only sums it up: all it asks.
                    Some(asked) => Reader::call(
                        who,
                        vendetta_kit::approval::card(
                            asked,
                            found.always.as_ref(),
                            found.deny_words,
                        ),
                    ),
                    None => Reader::new(who, found.text.trim().to_owned()),
                });
                self.mouse_to_terminal(true);
            }
            Act::SendAgain | Act::Discard | Act::SendNow | Act::Cancel => {
                let Some(topic) = self.model.open.clone() else {
                    return;
                };
                let Some(found) = self.model.chat.shown(Some(&topic), message) else {
                    return;
                };
                match act {
                    Act::SendAgain => self.model.send_again(&found),
                    Act::Discard => self.model.discard_failed(&found),
                    Act::Cancel if found.is_held() => self.model.cancel_waiting(&found),
                    Act::SendNow => {
                        self.model.press(Some(&topic), &found.id, actions::SEND_NOW);
                    }
                    _ => self
                        .model
                        .press(Some(&topic), &found.id, actions::CANCEL_WAITING),
                }
                self.generation += 1;
            }
            Act::AskAgain { row, no } => self.change_ask("group_ask_again", row, no),
            Act::CancelAsk { row, no } => self.change_ask("group_cancel_ask", row, no),
            Act::OpenChat(topic) => self.open_chat(&topic),
            Act::Reply => {
                if let Some(topic) = self.model.open.clone() {
                    self.model.ui(&topic).view.selected = Some(message.to_owned());
                    self.generation += 1;
                }
                self.reply();
            }
        }
    }

    pub(super) fn start_find(&mut self) {
        if self.reading().is_none() {
            return;
        }
        self.find = Some(Find::new());
        self.focus = Focus::Chat;
        self.generation += 1;
    }

    /// Keys the reader, the menu, or find take first; true when taken.
    pub(super) fn reading_key(&mut self, key: KeyEvent) -> bool {
        if let Some(reader) = self.reader.as_mut() {
            match reader.key(key) {
                Read::Stay => {}
                Read::Close => {
                    self.reader = None;
                    self.mouse_to_terminal(false);
                }
                Read::Copy => {
                    let text = reader.text.clone();
                    self.copy(text);
                }
            }
            return true;
        }
        if let Some(menu) = self.menu.as_mut() {
            let last = menu.entries.len().saturating_sub(1);
            let picked = match key.code {
                KeyCode::Esc | KeyCode::Char('.') => {
                    self.menu = None;
                    return true;
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    menu.at = (menu.at + 1).min(last);
                    None
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    menu.at = menu.at.saturating_sub(1);
                    None
                }
                KeyCode::Enter => Some(menu.at),
                KeyCode::Char(c) => c
                    .to_digit(10)
                    .map(|d| d as usize)
                    .filter(|d| (1..=menu.entries.len().min(9)).contains(d))
                    .map(|d| d - 1),
                _ => None,
            };
            if let Some(index) = picked {
                let menu = self.menu.take().expect("open");
                if let Some(entry) = menu.entries.into_iter().nth(index) {
                    self.run(&menu.message, entry.act);
                }
            }
            return true;
        }
        if self.focus != Focus::Chat {
            return false;
        }
        let Some(find) = self.find.as_mut() else {
            return false;
        };
        let typing = find.typing;
        match find.key(key) {
            Found::Pass => return false,
            Found::Stay => {}
            Found::Close => {
                self.find = None;
                self.generation += 1;
            }
            Found::Show => self.show_match(),
        }
        if typing || self.find.as_ref().is_some_and(|f| f.typing) {
            self.search();
        }
        true
    }

    fn search(&mut self) {
        if let Some(mut find) = self.find.take() {
            find.search(self.held());
            self.find = Some(find);
        }
    }

    fn show_match(&mut self) {
        self.search();
        let Some(id) = self
            .find
            .as_ref()
            .and_then(|f| f.current())
            .map(str::to_owned)
        else {
            return;
        };
        if let Some(topic) = self.reading() {
            self.model.ui(&topic).view.selected = Some(id.clone());
        }
        self.reveal = Some(id);
        self.generation += 1;
    }

    /// Once the transcript is drawn, scrolls to the message `reveal` names
    /// and selects it, a third of the way down.
    pub(super) fn reveal_drawn(&mut self, topic: &str) {
        let Some(id) = self.reveal.take() else {
            return;
        };
        let Some(drawn) = &self.drawn else {
            return;
        };
        let Some((_, range)) = drawn.transcript.spans.iter().find(|(span, _)| *span == id) else {
            return;
        };
        let total = drawn.transcript.lines.len();
        let height = self.height.max(1);
        let top = range.start.saturating_sub(height / 3);
        let view = &mut self.model.ui(topic).view;
        view.scroll = total.saturating_sub(top + height);
        view.selected = Some(id);
        // The selection mark is drawn into the lines: draw them again.
        self.generation += 1;
        self.drawn = None;
    }

    /// Find's bar over the transcript's top line, and the menu over its foot.
    pub(super) fn draw_find_and_menu(&mut self, frame: &mut Frame, area: Rect) {
        if let Some(find) = &self.find
            && area.height > 0
        {
            let bar = Rect { height: 1, ..area };
            frame.render_widget(Clear, bar);
            frame.render_widget(Paragraph::new(find.line()), bar);
        }
        if let Some(menu) = &self.menu {
            actions::draw(frame, area, menu);
        }
        if let Some(menu) = &self.chat_menu {
            draw_chat_menu(frame, area, menu);
        }
    }

    pub(super) fn draw_reader(&mut self, frame: &mut Frame, area: Rect) {
        if let Some(reader) = self.reader.as_mut() {
            reader.draw(frame, area);
        }
    }
}

/// A chat's actions, listed over the foot of `area`.
pub(super) fn draw_chat_menu(frame: &mut Frame, area: Rect, menu: &super::chat_actions::Menu) {
    let labels: Vec<(&str, bool)> = menu
        .entries
        .iter()
        .map(|e| (e.label.as_str(), e.enabled))
        .collect();
    actions::draw_list(
        frame,
        area,
        "This chat · 1–9 or ↑↓ Enter · Esc closes",
        &labels,
        menu.at,
    );
}
