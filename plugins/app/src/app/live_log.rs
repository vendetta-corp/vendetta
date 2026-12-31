//! Which chats the apps draw from the message log (`Topic::log`), and what a list says of those
//! (`wire::ChatLine`): docs/app-protocol.md, "A live chat from the log". A chat no kept one is known
//! of names none, and is drawn from its messages. Nothing here is saved: how much is unread and up
//! to where a chat was read is what `reads.rs` keeps, whichever way the chat is drawn.

use super::{log::is_shared, *};
use crate::media_store::{FilesOf, Noted};
use std::borrow::Cow;
use vendetta_kit::models::{AgentState, Message};
use vendetta_protocol::rpc::chat_log::{LogRow, QueuedRow};

/// How much later than it was said a message lands here.
const LANDS_MS: i64 = 5_000;

/// How long after it was sent a message may still get the name of its row.
const NAMED_MS: i64 = 10_000;

#[derive(Default)]
pub(crate) struct LiveLogs {
    /// The kept chats, by conversation as this endpoint names it.
    kept: HashMap<String, KeptChat>,
    /// The chats that name their log.
    named: HashMap<String, wire::ChatInLog>,
    /// Up to which row of that each was read.
    read: HashMap<String, u64>,
    /// Those of them whose row is still to be found by the time of what was read last.
    unplaced: HashSet<String>,
    lines: BTreeMap<String, wire::ChatLine>,
    /// Each chat's newest reply that came live, before the log says it.
    newest: HashMap<String, Newest>,
    /// Of the owner's messages held here, by ID: the chat of the log each was sent in, and the place
    /// of its newest row then.
    sent_after: HashMap<String, (String, u64)>,
    /// The queues the apps were told of.
    pub(super) queues: HashMap<String, wire::Queue>,
}

struct Newest {
    log_chat: String,
    said_ms: i64,
    preview: String,
}

/// A kept chat, as its list says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeptChat {
    pub log: wire::ChatInLog,
    /// The place of its newest row, and when that was said.
    pub n: u64,
    pub at_ms: i64,
    pub created_ms: i64,
    /// Its newest message: when it was said, and that in one line.
    pub said: Option<(i64, String)>,
    /// Who of a group wrote that.
    pub by: Option<u32>,
    pub queue: Vec<QueuedRow>,
    /// Its messages are in another log.
    pub queue_only: bool,
}

/// One chat as a device read it.
#[derive(Clone, Debug, Default)]
pub(crate) struct ReadTo {
    pub topic: Option<String>,
    /// The newest message read.
    pub upto: u64,
    pub row: Option<RowRead>,
}

/// The newest row read, and when it was said.
#[derive(Clone, Debug)]
pub(crate) struct RowRead {
    pub log_chat: String,
    pub n: u64,
    pub at_ms: i64,
}

/// What a list says of a message.
pub(crate) fn in_a_line(message: wire::Message) -> Option<String> {
    let said = Message::from_wire(message).row_preview(AgentState::Idle);
    Some(said).filter(|said| !said.is_empty())
}

impl State {
    /// Chats of the log of `worker` as they are now, by conversation as this endpoint names it; all
    /// it has when `whole`.
    pub(crate) fn logs_listed(
        &mut self,
        worker: &str,
        chats: Vec<(String, KeptChat)>,
        whole: bool,
    ) {
        let mut moved: HashSet<String> = HashSet::new();
        if whole {
            let before = self.logs.kept.iter();
            let before = before.filter(|(_, kept)| kept.log.worker == worker);
            moved.extend(before.map(|(key, _)| key.clone()));
            self.logs.kept.retain(|key, _| !moved.contains(key));
        }
        for (key, chat) in chats {
            // A conversation kept twice is the chat made last.
            let known = self.logs.kept.get(&key);
            if known
                .is_none_or(|known| known.log == chat.log || known.created_ms <= chat.created_ms)
            {
                self.logs.kept.insert(key.clone(), chat);
                moved.insert(key);
            }
        }
        self.sync_logs(|key| moved.contains(key));
    }

    /// Chats of the log of `worker` that are gone.
    pub(crate) fn logs_gone(&mut self, worker: &str, ids: &[String]) {
        let gone = |kept: &KeptChat| kept.log.worker == worker && ids.contains(&kept.log.chat);
        let keys: HashSet<String> = (self.logs.kept.iter())
            .filter(|(_, kept)| gone(kept))
            .map(|(key, _)| key.clone())
            .collect();
        self.logs.kept.retain(|key, _| !keys.contains(key));
        self.sync_logs(|key| keys.contains(key));
    }

    /// The computers whose logs are known here, or the people.
    pub(crate) fn logged_workers(&self, people: bool) -> HashSet<String> {
        let kept = self.logs.kept.values();
        let workers = kept.map(|kept| &kept.log.worker);
        let workers = workers.filter(|worker| is_shared(worker) == people);
        workers.cloned().collect()
    }

    /// Names the log of each chat whose conversation `of` takes, or no more, and says what a list
    /// says of it.
    pub(super) fn sync_logs(&mut self, of: impl Fn(&str) -> bool) {
        let launched = self.persisted.topics.keys();
        let launched = launched.filter(|topic| self.launch_of(topic).is_some());
        let groups = self.persisted.topics.keys();
        let groups = groups.filter(|topic| self.group_chat_of(topic).is_some());
        let mut topics: Vec<String> = (self.conversation_keys.keys().chain(launched).chain(groups))
            .filter(|topic| self.conversation_now(topic).is_some_and(|key| of(&key)))
            .cloned()
            .collect();
        let unbound = self.logs.named.keys();
        let unbound = unbound.filter(|topic| self.conversation_now(topic).is_none());
        topics.extend(unbound.cloned());
        topics.sort_unstable();
        topics.dedup();
        for topic in topics {
            self.sync_log(&topic);
        }
    }

    pub(super) fn sync_log(&mut self, topic: &str) {
        self.queue_moved(topic);
        let now = self.log_now(topic);
        if now.as_ref() == self.logs.named.get(topic) {
            self.line_moved(topic);
            return;
        }
        self.logs.read.remove(topic);
        self.logs.unplaced.remove(topic);
        match now {
            Some(log) => {
                self.logs.named.insert(topic.to_owned(), log);
                self.place_all_read(topic);
                if !self.logs.read.contains_key(topic) {
                    self.logs.unplaced.insert(topic.to_owned());
                }
                self.name_log_of_messages(topic);
            }
            None => {
                self.logs.named.remove(topic);
            }
        }
        // First what the list says: an app takes it for the log the chat then names.
        self.line_moved(topic);
        if let Some(meta) = self.topic(topic).cloned() {
            self.emit_topic(&meta);
        }
    }

    pub(super) fn topic_log(&self, topic: &str) -> Option<wire::ChatInLog> {
        self.logs.named.get(topic).cloned()
    }

    /// The kept chat of the conversation a chat has now.
    pub(super) fn kept_of(&self, topic: &str) -> Option<&KeptChat> {
        self.kept_with_queue(topic).filter(|kept| !kept.queue_only)
    }

    pub(super) fn kept_with_queue(&self, topic: &str) -> Option<&KeptChat> {
        self.logs.kept.get(&*self.conversation_now(topic)?)
    }

    /// Tells the apps a chat's queue, when it is not what they know.
    fn queue_moved(&mut self, topic: &str) {
        let known = self.logs.queues.get(topic);
        if known.is_none() && self.queued_rows(topic).is_empty() {
            return;
        }
        let queue = self.queue(topic);
        if known != Some(&queue) {
            self.emit(wire::frame("queue", &queue));
            self.logs.queues.insert(topic.to_owned(), queue);
        }
    }

    /// The conversation a chat has: the one the router bound, else the one its launch begins, or
    /// that a group's rows are kept under.
    fn conversation_now(&self, topic: &str) -> Option<Cow<'_, str>> {
        let launched = || self.launch_of(topic)?.conversation_key.as_ref();
        let bound = self.conversation_keys.get(topic).or_else(launched);
        let bound = bound.map(|key| Cow::Borrowed(key.as_str()));
        bound.or_else(|| self.group_key(topic))
    }

    /// The chat of the log a chat is drawn from now.
    fn log_now(&self, topic: &str) -> Option<wire::ChatInLog> {
        self.topic(topic)?;
        Some(self.kept_of(topic)?.log.clone())
    }

    /// The chat of the log that what lands in `topic` now is of.
    pub(super) fn log_chat_of(&self, topic: &Option<String>) -> Option<String> {
        Some(self.kept_of(topic.as_deref()?)?.log.chat.clone())
    }

    pub(super) fn name_log(&self, message: &mut wire::Message) {
        let log_chat = self.log_chat_of(&message.topic);
        name_log(message, log_chat);
    }

    /// Notes how far the log goes as the owner's `message` is sent.
    pub(super) fn note_sent_after(&mut self, message: &wire::Message) {
        if message.from == Sender::Owner
            && let Some(kept) = message.topic.as_ref().and_then(|topic| self.kept_of(topic))
        {
            let after = (kept.log.chat.clone(), kept.n);
            self.logs.sent_after.insert(message.id.clone(), after);
        }
    }

    /// Whether `row` was in the log before the owner's message `id` was sent.
    pub(super) fn is_before(&self, row: &LogRow, id: &str) -> bool {
        let after = self.logs.sent_after.get(id);
        after.is_some_and(|(chat, newest)| {
            *chat == row.chat && row.n.is_some_and(|n| n.cast_unsigned() <= *newest)
        })
    }

    /// Lets go of what is noted of a message no longer held.
    pub(super) fn forget_message(&mut self, id: &str) {
        self.went_again.retain(|_, last| last != id);
        self.logs.sent_after.remove(id);
    }

    /// A message landed or changed: what a list says of its chat follows.
    pub(super) fn said_in_list(&mut self, message: &wire::Message) {
        if let Some(topic) = &message.topic {
            self.note_newest(message);
            self.line_moved(topic);
        }
    }

    /// The same of the messages that landed before the log had the chat.
    fn name_log_of_messages(&mut self, topic: &str) {
        for id in self.unnamed_of(topic) {
            self.emit_edit(&Some(topic.to_owned()), &id);
        }
    }

    fn unnamed_of(&self, topic: &str) -> Vec<String> {
        let messages = self.messages.get(&Some(topic.to_owned()));
        let messages = messages.into_iter().flatten();
        messages
            .filter(|message| message.log_chat.is_none() && names_rows(message))
            .map(|message| message.id.clone())
            .collect()
    }

    /// A chat has another conversation than `before`, as after `/clear`: what landed until now is of
    /// no chat of the log that it will name.
    pub(super) fn left_conversation(&mut self, topic: &str, before: &str) {
        let own = vendetta_protocol::on_its_worker(before);
        if vendetta_protocol::conversation_identity(own).is_none() {
            return;
        }
        let left = self.logs.kept.get(before);
        let left = left.map(|kept| kept.log.chat.clone()).unwrap_or_default();
        let key = Some(topic.to_owned());
        for id in self.unnamed_of(topic) {
            if let Some(message) = self.message_mut(&key, &id) {
                message.log_chat = Some(left.clone());
            }
            self.emit_edit(&key, &id);
        }
    }

    /// Notes the newest reply that came live, for the list; not a team update's, which folds.
    fn note_newest(&mut self, message: &wire::Message) {
        let final_reply = message.from == Sender::Agent
            && message.format == TextFormat::Markdown
            && message.responses.is_empty()
            && !message.routine;
        let (Some(topic), Some(log_chat), Some(said_ms)) = (
            message.topic.as_ref().filter(|_| final_reply),
            message.log_chat.as_ref(),
            message.said.iter().max().copied(),
        ) else {
            return;
        };
        // A long reply's first part stands for it.
        let known = self.logs.newest.get(topic);
        if known.is_some_and(|known| known.log_chat == *log_chat && known.said_ms >= said_ms) {
            return;
        }
        if let Some(preview) = in_a_line(message.clone()) {
            let newest = Newest {
                log_chat: log_chat.clone(),
                said_ms,
                preview,
            };
            self.logs.newest.insert(topic.clone(), newest);
        }
    }

    /// Tells what a list says of a chat, when that changed.
    pub(super) fn line_moved(&mut self, topic: &str) {
        let Some(line) = self.log_line(topic) else {
            self.logs.lines.remove(topic);
            return;
        };
        if self.logs.lines.get(topic) != Some(&line) {
            self.emit(wire::tagged("chat_line", &line));
            self.logs.lines.insert(topic.to_owned(), line);
        }
    }

    pub(super) fn log_line(&self, topic: &str) -> Option<wire::ChatLine> {
        let log = self.logs.named.get(topic)?;
        let kept = self.kept_of(topic).filter(|kept| kept.log == *log)?;
        let unread = self.unread_of(self.topic(topic)?);
        let (mut active_ms, mut preview) = match &kept.said {
            Some((at_ms, said)) => {
                let said = self.group_said(topic, kept, said).unwrap_or(said.clone());
                (*at_ms, Some(said))
            }
            None => (kept.created_ms, None),
        };
        if let Some(newest) = self.logs.newest.get(topic)
            && newest.log_chat == log.chat
            && newest.said_ms > active_ms
        {
            (active_ms, preview) = (newest.said_ms, Some(newest.preview.clone()));
        }
        // Something is unread, so not all is read: its row may have come before it did.
        let most = kept.n.saturating_sub(u64::from(unread > 0));
        let read_n = self.logs.read.get(topic).copied().unwrap_or_default();
        Some(wire::ChatLine {
            topic: topic.to_owned(),
            preview,
            active_ms,
            unread,
            read_n: read_n.min(most),
            newest_n: kept.n,
            log_chat: log.chat.clone(),
        })
    }

    /// What a snapshot says of each chat with a log.
    pub(super) fn chat_lines(&self) -> Vec<wire::ChatLine> {
        let lines = self.logs.lines.values();
        let shown = |topic: &str| self.topic(topic).is_some() && !self.hidden(topic);
        lines.filter(|line| shown(&line.topic)).cloned().collect()
    }

    /// How much of a chat is unread, as the apps count it from its messages (the kit's `unread`):
    /// of a muted one only what sounds all the same.
    pub(super) fn unread_of(&self, meta: &TopicMeta) -> u32 {
        let unread = meta.unread.iter().filter(|id| **id > meta.read);
        let count = if self.chat_muted(&meta.id) {
            let topic = Some(meta.id.clone());
            let sounds = |id: &&u64| {
                self.message(&topic, &id.to_string()).is_some_and(|it| {
                    it.approval.is_some() || it.alert.is_some() || it.timer.is_some()
                })
            };
            unread.filter(sounds).count()
        } else {
            unread.count()
        };
        u32::try_from(count).unwrap_or(u32::MAX)
    }

    /// With nothing unread a chat is read up to its newest row, a group up to the newest that was
    /// looked at: what landed since may be unread.
    pub(super) fn place_all_read(&mut self, topic: &str) {
        let Some(meta) = self.topic(topic) else {
            return;
        };
        if self.logs.named.contains_key(topic)
            && !meta.unread.iter().any(|id| *id > meta.read)
            && let Some(kept) = self.kept_of(topic)
        {
            let counted = self.group_chat_of(topic).and_then(|it| it.counted);
            let n = counted.map_or(kept.n, |counted| counted.min(kept.n));
            // A device may have named one further on.
            let read = self.logs.read.entry(topic.to_owned()).or_default();
            *read = n.max(*read);
            self.logs.unplaced.remove(topic);
        }
    }

    /// Up to which row a chat was read, as far as that is known.
    pub(super) fn row_read_of(&self, topic: &str) -> u64 {
        self.logs.read.get(topic).copied().unwrap_or(0)
    }

    /// The chats whose read row is to be found, with when what was read last landed: those of
    /// computers, or of people.
    pub(crate) fn unplaced_reads(&mut self, people: bool) -> Vec<(String, wire::ChatInLog, i64)> {
        let named = &self.logs.named;
        let of = |topic: &String| {
            let log = named.get(topic);
            log.is_some_and(|log| is_shared(&log.worker)) == people
        };
        let topics: Vec<_> = self.logs.unplaced.extract_if(of).collect();
        let topics = topics.into_iter();
        let place = |topic: String| {
            let read = self.topic(&topic)?.read;
            let log = self.topic_log(&topic)?;
            (read > 0).then(|| (topic, log, (read / 1000).cast_signed()))
        };
        topics.filter_map(place).collect()
    }

    /// A chat whose read row could not be asked for: it is still to be found.
    pub(crate) fn still_unplaced(&mut self, topic: String, log: &wire::ChatInLog) {
        if self.logs.named.get(&topic) == Some(log) && !self.logs.read.contains_key(&topic) {
            self.logs.unplaced.insert(topic);
        }
    }

    pub(crate) fn place_read(&mut self, topic: &str, log: &wire::ChatInLog, n: u64) {
        if self.logs.named.get(topic) == Some(log) {
            // A reply said before what was read may have come since, and is still to be counted.
            let counted = self.group_chat_of(topic).and_then(|it| it.counted);
            let n = counted.map_or(n, |counted| counted.min(n));
            let read = self.logs.read.entry(topic.to_owned()).or_default();
            *read = n.max(*read);
            self.line_moved(topic);
        }
    }

    /// Whether `row` is of the chat of the log that `topic` names now; `None` for one of another,
    /// which moves nothing. Else how far that is known to go, and when its newest was said.
    pub(crate) fn newest_row(
        &self,
        topic: &str,
        log_chat: &str,
    ) -> Option<(wire::ChatInLog, u64, i64)> {
        let log = self.logs.named.get(topic)?;
        let kept = self.kept_of(topic).filter(|kept| kept.log == *log)?;
        let said_ms = kept.said.as_ref().map_or(0, |(at_ms, _)| *at_ms);
        (log.chat == log_chat).then(|| (log.clone(), kept.n, kept.at_ms.max(said_ms)))
    }

    /// Notes the newest row read of a chat, and gives the newest message that is read with it.
    fn row_read(&mut self, topic: &str, row: &RowRead) -> Option<u64> {
        let (_, newest_n, _) = self.newest_row(topic, &row.log_chat)?;
        let read = self.logs.read.entry(topic.to_owned()).or_default();
        *read = row.n.min(newest_n).max(*read);
        self.logs.unplaced.remove(topic);
        // A group's are counted from its rows, by when each was said.
        let lands_ms = if self.group_chat_of(topic).is_some() {
            0
        } else {
            LANDS_MS
        };
        let meta = self.topic(topic)?;
        let key = Some(topic.to_owned());
        let is_read = |id: &u64| match self.message(&key, &id.to_string()) {
            Some(message) => match message.said.iter().max() {
                Some(said_ms) if names_rows(message) && *said_ms > 0 => *said_ms <= row.at_ms,
                // No row says it: only the newest message read does.
                _ => false,
            },
            // From before a restart, so its row came long ago.
            None => {
                let landed_ms = (id / 1000).cast_signed();
                row.n >= newest_n || landed_ms <= row.at_ms + lands_ms
            }
        };
        meta.unread.iter().copied().filter(is_read).max()
    }

    /// Marks each chat read as far as a device read it, its messages and its rows: neither is unread
    /// again as the other, whichever of the two the device sent.
    pub(crate) fn read_to(&mut self, reads: &[ReadTo]) -> Result<()> {
        let mut marks = Vec::with_capacity(reads.len());
        let mut rows = Vec::new();
        for read in reads {
            let mut upto = read.upto;
            if let (Some(topic), Some(row)) = (&read.topic, &read.row) {
                let before = self.logs.read.get(topic).copied();
                upto = upto.max(self.row_read(topic, row).unwrap_or(0));
                if self.logs.read.get(topic).copied() != before
                    && self.topic(topic).is_some_and(|meta| meta.read >= upto)
                {
                    rows.push(topic.clone());
                }
            }
            marks.push((read.topic.clone(), upto));
        }
        self.mark_reads(&marks)?;
        // Those whose messages were all read before.
        for topic in rows {
            let upto = self.topic(&topic).map_or(0, |meta| meta.read);
            self.emit_read(Some(&topic), upto);
        }
        Ok(())
    }

    /// Tells the devices up to where a chat was read.
    pub(super) fn emit_read(&mut self, topic: Option<&str>, upto: u64) {
        let mut read = json!({"type": "read", "topic": topic, "upto": upto.to_string()});
        if let Some(line) = topic.and_then(|topic| self.log_line(topic)) {
            read["n"] = line.read_n.into();
            read["log_chat"] = line.log_chat.into();
        }
        self.emit(read);
        if let Some(topic) = topic {
            self.line_moved(topic);
        }
    }

    /// The kept chat that has the row of a message whose files were just noted, and when that was
    /// said.
    pub(crate) fn row_of_noted(&self, noted: &Noted) -> Option<(wire::ChatInLog, i64)> {
        let messages = self.messages.get(&Some(noted.topic.clone()))?;
        let mut messages = messages.iter().rev();
        let message = messages.find(|message| match &noted.of {
            FilesOf::Reply(anchor) => message.anchor.as_ref() == Some(anchor),
            FilesOf::Sent(source) => message.sources.contains(source),
        })?;
        let said_ms = message
            .said
            .iter()
            .max()
            .copied()
            .filter(|said| *said > 0)?;
        Some((self.kept_of(&noted.topic)?.log.clone(), said_ms))
    }

    /// Whether a message just sent in a chat of the log of `worker` has no name for its row yet: an
    /// app that gets the row first shows both.
    pub(crate) fn awaits_a_row(&self, worker: &str, now_ms: i64) -> bool {
        let mut named = self.logs.named.iter();
        named.any(|(topic, log)| {
            let messages = self
                .messages
                .get(&Some(topic.clone()))
                .into_iter()
                .flatten();
            let mut new = messages
                .rev()
                .take_while(|message| message.ts > now_ms - NAMED_MS);
            log.worker == worker
                && new.any(|message| {
                    message.from == Sender::Owner
                        && message.origin.is_none()
                        && message.sources.is_empty()
                        && message.receipt != Some(wire::Receipt::Waiting)
                        && super::sent_rows::in_a_turn(message)
                })
        })
    }

    /// The kept chat of the conversation a link's `hash` names. One someone shares is reached by its
    /// chat alone.
    pub(crate) fn linked_log(&self, hash: &str) -> Option<wire::ChatInLog> {
        let hash = hash.to_ascii_lowercase();
        let kept = self.logs.kept.iter();
        let mut kept = kept.filter(|(_, kept)| !is_shared(&kept.log.worker));
        let named = kept.find(|(key, _)| self.names(&json!({"conversation_key": key}), &hash));
        named.map(|(_, kept)| kept.log.clone())
    }

    /// The kept chat `id`, as the chat `topic` has it. A person's is that only in its own chat: the
    /// IDs there are theirs to choose, and may be as one's here.
    pub(crate) fn log_with(&self, topic: Option<&str>, id: &str) -> Option<wire::ChatInLog> {
        let own = topic.and_then(|topic| self.logs.named.get(topic));
        if let Some(log) = own.filter(|log| log.chat == id) {
            return Some(log.clone());
        }
        let mut kept = self.logs.kept.values().map(|kept| &kept.log);
        let found = kept.find(|log| log.chat == id && !is_shared(&log.worker));
        found.cloned()
    }
}

/// Says of which chat of the log the rows a message names are.
pub(super) fn name_log(message: &mut wire::Message, log_chat: Option<String>) {
    if message.log_chat.is_none() && names_rows(message) {
        message.log_chat = log_chat;
    }
}

/// Whether a message names rows of the log, or a call that has one.
fn names_rows(message: &wire::Message) -> bool {
    message.call.is_some() || message.sources.iter().any(|source| !source.is_empty())
}
