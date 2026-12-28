//! The chats an app draws from the message log (`live_log`): what is drawn of one now, and what its
//! list says and reads of it.

use super::Chat;
use crate::live_log::Composed;
use crate::log::LogBook;
use crate::models::{AgentState, Delivery, Format, Message, Sender, Topic};
use vendetta_app_wire::{self as wire, LogRow};

/// A chat of the log as it is drawn.
#[derive(Clone, Default)]
pub(super) struct Logged {
    drawn: Composed,
    /// The place of its newest row here, and the chat in the log that is of.
    newest: Option<(u64, String)>,
    /// Its newest rows were here.
    read: bool,
}

/// Of the messages of a chat that goes, for the one they move to: its `Topic::unnamed`, and their
/// `newest_unnamed`, which counts where it never got a `log`.
pub(super) type Unnamed = (Option<u64>, u64);

/// The newest of a chat's messages that names no row, wherever it stands: a server that names them may
/// have brought older ones since.
pub(super) fn newest_unnamed(messages: &[Message]) -> u64 {
    let unnamed = messages.iter().filter(|m| !m.history && !m.names_row());
    unnamed.map(Message::numeric_id).max().unwrap_or(0)
}

impl Chat {
    /// Another chat engine holding and drawing the same.
    pub fn copied(&self) -> Chat {
        let mut chat = Chat::new();
        chat.state = self.state.clone();
        chat.logged = self.logged.clone();
        chat
    }

    /// When a chat was last active: by the server's line of one of the log, else by its messages.
    pub fn active(&self, k: &str) -> Option<i64> {
        match self.state.topics.get(k) {
            Some(topic) if self.line(Some(k)).is_some() => Some(self.activity(topic)),
            _ => super::last_active(self.list(k)),
        }
    }

    /// The chat in the log an app's chat is drawn from; none for one drawn from its messages.
    pub fn log_of(&self, topic: Option<&str>) -> Option<&wire::ChatInLog> {
        self.state.topics.get(topic?)?.log.as_ref()
    }

    /// Draws a chat of the log anew, from what `book` has of it and what came live: the app calls it
    /// when either changed, and again after `Composed::again_ms`. Nothing for any other chat, nor for
    /// one that still draws its messages (`draws_messages`) before its rows are read.
    pub fn draw_logged(&mut self, topic: &str, book: &mut LogBook, now_ms: i64) -> Option<i64> {
        let log = self.log_of(Some(topic)).cloned();
        let Some(log) = log else {
            self.logged.remove(topic);
            return None;
        };
        self.see_rows(topic, &book.rows(&log.worker, &log.chat));
        let read = book.stand(&log.worker, &log.chat).read;
        if self.state.unswitched.contains(topic) && !read {
            return None;
        }
        self.state.unswitched.remove(topic);
        let unnamed = self.state.topics[topic].unnamed.unwrap_or(0);
        let running = self.state.topics[topic].state == AgentState::Running;
        let mut drawn = self.logged.remove(topic).unwrap_or_default().drawn;
        let live = (self.list(topic), unnamed);
        book.live(&log, topic, live, running, now_ms, &mut drawn);
        let again_ms = drawn.again_ms;
        let newest = drawn.newest().map(|n| (n, log.chat));
        let logged = Logged {
            drawn,
            newest,
            read,
        };
        self.logged.insert(topic.to_owned(), logged);
        again_ms
    }

    /// Lets go of the messages kept here, or not confirmed, whose row is among `rows`: they have arrived.
    fn see_rows(&mut self, topic: &str, rows: &[&LogRow]) {
        let unconfirmed = |m: &Message| {
            m.from == Sender::Owner
                && m.delivery == Some(Delivery::Failed)
                && m.error.as_deref() == Some(super::UNCONFIRMED)
        };
        let kept = (self.list(topic).iter()).filter(|m| m.keeps() || unconfirmed(m));
        let kept: Vec<String> = kept.filter_map(|m| m.client_id.clone()).collect();
        for id in kept {
            if rows.iter().any(|row| row.request.as_ref() == Some(&id)) {
                self.update_local(&id, |m| {
                    m.stop_waiting();
                    m.delivery = Some(Delivery::Accepted);
                    m.error = None;
                    m.went_to.clear();
                    m.let_go();
                });
            }
        }
    }

    /// Whether a chat is drawn from its messages: one with no `log`, or that showed them as it got it
    /// and whose rows are not read yet, so nothing it shows goes while they are on their way.
    pub fn draws_messages(&self, topic: &str) -> bool {
        self.log_of(Some(topic)).is_none() || self.state.unswitched.contains(topic)
    }

    /// Before `topic` takes the place of the one known by its ID.
    pub(super) fn switches(&mut self, topic: &Topic) {
        let known = self.state.topics.get(&topic.id);
        if topic.log.is_none() {
            self.state.unswitched.remove(&topic.id);
        } else if known.is_some_and(|known| known.log.is_none()) && !self.list(&topic.id).is_empty()
        {
            self.state.unswitched.insert(topic.id.clone());
        }
    }

    /// What this device alone knows of a chat goes on in its `topic` as the server says it anew.
    pub(super) fn carry(&self, topic: &mut Topic) {
        if let Some(known) = self.state.topics.get(&topic.id) {
            topic.read = topic.read.max(known.read);
            topic.unnamed = known.unnamed;
        }
    }

    /// Before messages of another chat move to `topic`: what of them is from before stays so.
    pub(super) fn joins(&mut self, topic: &str, (known, newest): Unnamed) {
        let own = newest_unnamed(self.list(topic));
        if let Some(topic) = self.state.topics.get_mut(topic)
            && (known.is_some() || topic.unnamed.is_some())
        {
            let unnamed = known.unwrap_or(newest).max(topic.unnamed.unwrap_or(own));
            topic.unnamed = Some(unnamed);
        }
    }

    /// What was set aside (`unclaimed`) of the chat `fleet_key` names, and what `joins` takes of it.
    pub(super) fn claim(&mut self, fleet_key: &str) -> Option<(Vec<Message>, Unnamed)> {
        let held = self.state.unclaimed.remove(fleet_key)?;
        self.state.unclaimed_titles.remove(fleet_key);
        self.changes.unplaced = true;
        let known = self.state.unclaimed_unnamed.remove(fleet_key);
        let newest = newest_unnamed(&held);
        Some((held, (known, newest)))
    }

    /// A chat got its `log`, if this is the first time: what is held of it is from before.
    pub(super) fn names_rows_from_here(&mut self, k: &str) {
        let is_first = |topic: &Topic| topic.log.is_some() && topic.unnamed.is_none();
        if self.state.topics.get(k).is_some_and(is_first) {
            let unnamed = newest_unnamed(self.list(k));
            if let Some(topic) = self.state.topics.get_mut(k) {
                topic.unnamed = Some(unnamed);
            }
        }
    }

    /// Marks a chat read, or nothing while it shows none of its newest yet: its newest message, and
    /// its newest row drawn (`mark_rows_read`). `all`, as from a list: also past what is drawn.
    pub fn mark_shown_read(
        &mut self,
        topic: Option<&str>,
        all: bool,
    ) -> (Option<u64>, Option<(u64, String)>) {
        let waits = topic.is_some_and(|topic| {
            !self.draws_messages(topic) && !self.logged.get(topic).is_some_and(|l| l.read)
        });
        if waits && !all {
            return (None, None);
        }
        let rows = self.mark_rows_read(topic, all);
        (self.mark_all_read(topic), rows)
    }

    /// What is drawn of a chat of the log now.
    pub fn logged(&self, topic: Option<&str>) -> Option<&Composed> {
        self.log_of(topic)?;
        self.logged.get(topic?).map(|logged| &logged.drawn)
    }

    /// What the server says of a chat of the log, while it is of the one the chat has now.
    pub(crate) fn line(&self, topic: Option<&str>) -> Option<&wire::ChatLine> {
        let line = self.state.lines.get(topic?)?;
        (self.log_of(topic)?.chat == line.log_chat).then_some(line)
    }

    /// The newest that came live and is not in the log yet, as a list says it: an open card, a
    /// running turn's words, or a message on its way.
    pub(super) fn newest_live(&self, topic: &str, state: AgentState) -> Option<&Message> {
        let live = self.list(topic).iter().rev();
        let mut live = live.filter(|message| !message.history).peekable();
        let newest = live.peek().copied();
        let card = live.find(|message| {
            message.is_open_question()
                || message.is_open_approval()
                || message.is_terminal_approval()
        });
        card.or(newest.filter(|message| {
            (message.from == Sender::Owner && message.numeric_id() == 0)
                || (state == AgentState::Running && message.format == Format::Progress)
        }))
    }

    /// Marks the rows read of a chat of the log with something unread, up to the newest drawn, or
    /// with `all` to the newest there is: its place and the chat it is of, to send with the newest
    /// live message's ID. None where that is not past the last one read.
    pub fn mark_rows_read(&mut self, topic: Option<&str>, all: bool) -> Option<(u64, String)> {
        let topic = topic?;
        self.line(Some(topic))?;
        let drawn = self.logged.get(topic).and_then(|l| l.newest.clone());
        let line = self.state.lines.get_mut(topic)?;
        let drawn = drawn.filter(|(_, chat)| *chat == line.log_chat);
        let drawn = drawn.map_or(0, |(n, _)| n);
        let newest = if all { drawn.max(line.newest_n) } else { drawn };
        if newest <= line.read_n || line.unread == 0 {
            return None;
        }
        line.read_n = newest;
        // The line can come before its row: that one is still to be marked, once drawn.
        if newest >= line.newest_n {
            line.unread = 0;
        }
        self.changes.topics.insert(topic.to_owned());
        Some((newest, line.log_chat.clone()))
    }

    /// The drawn message a reply's anchor names in a chat (`references::reply`).
    pub fn reference_reply(&self, topic: Option<&str>, anchor: &str) -> Option<String> {
        crate::references::reply(self.drawn(&super::key(topic)), anchor)
    }

    /// Where a message drawn in a chat stands among them.
    pub fn drawn_at(&self, k: &str, id: &str) -> Option<usize> {
        self.drawn(k).iter().position(|message| message.id == id)
    }

    /// When the oldest and the newest message drawn in a chat were said; none without any.
    pub fn drawn_span(&self, k: &str) -> Option<(i64, i64)> {
        let times = || self.drawn(k).iter().map(|message| message.ts);
        times().min().zip(times().max())
    }

    /// The messages a chat shows: those drawn from the log for one of its chats.
    pub fn drawn(&self, k: &str) -> &[Message] {
        match self.log_of(Some(k)) {
            Some(_) if !self.state.unswitched.contains(k) => {
                self.logged(Some(k)).map_or(&[], |drawn| &drawn.messages)
            }
            _ => self.list(k),
        }
    }
}
