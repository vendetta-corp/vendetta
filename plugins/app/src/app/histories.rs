//! Which chats' earlier messages are read from their transcripts: messages live in memory, so
//! after a restart every chat says its history is not read yet, until the router read it.
//!
//! | A chat's history is | Shown | Moves on when |
//! |---|---|---|
//! | not read, waiting | `retrying` | the router reads it: opened ones first, idle ones last |
//! | not read, failed | `failed` | its pause ends, its worker is back, Retry, or it is opened |
//! | read whole | nothing | never; what came since the read is caught up on when the link is back |
//! | read, its newest message kept | nothing | opened, or any message of it: read again whole |
//!
//! Only a read moves a chat to the last two. Live messages come in each state, and a restart
//! puts every chat in the first. `every_app_has_every_message_once_whatever_happened` walks
//! random orders of these.
use super::known::Known;
use super::state::{older_limit, older_result, order_key};
use super::*;
use vendetta_app_wire::copies::{Copies, EARLY_MS, Shown, pair};
use vendetta_protocol::rpc::conversation::GivenRow;
use vendetta_protocol::services::AppHistory;

/// How recently a chat was active for its history to be read before an app opens it.
const RECENT_MS: i64 = 24 * 60 * 60 * 1000;
/// Chats opened and still waiting, the latest.
const MAX_OPENED: usize = 32;

#[derive(Default)]
pub(crate) struct Histories {
    /// Chats without their history: not read yet or being read (`retrying`), or unreadable.
    unread: HashMap<String, wire::TopicHistory>,
    /// Chats whose conversation no worker has any more.
    missing: HashSet<String>,
    /// Those of them this router has not looked for yet: opened, one goes first.
    missing_before: HashSet<String>,
    /// Chats whose history was read since this process started, and shows.
    read: HashSet<String>,
    /// Until when each chat shows everything, by its conversation's history entry; before it
    /// was read, when it was last active as this process started.
    whole: HashMap<String, i64>,
    since: HashMap<String, i64>,
    /// Chats whose transcript goes back further than what was read of it, and those that let go
    /// of messages since.
    goes_on: HashSet<String>,
    let_go: HashSet<String>,
    /// Chats nobody opened that did nothing lately: read, and only their newest message kept
    /// here and sent. One that is opened is read again whole.
    tails: HashSet<String>,
    /// The owner's messages whose row of the message log their entry named: another entry, another row.
    rows_by_entry: HashSet<String>,
    /// Pages of earlier messages apps wait for.
    pub(super) pages: Vec<Page>,
    /// The chats whose Retry the router has not taken yet.
    retries: Vec<String>,
    /// The chats without their history that an app opened, the latest last.
    opened: Vec<String>,
}

/// An `older` request the transcript answers.
pub(super) struct Page {
    pub(super) id: u64,
    connection: u64,
    request: wire::Older,
    /// Read up to here.
    before_ms: i64,
}

impl Histories {
    /// As a process starts: no chat of the last one's has its history.
    pub(super) fn restarted(topics: &BTreeMap<String, TopicMeta>) -> Self {
        let unread = topics
            .values()
            .filter(|topic| !topic.deleted && topic.start.is_none())
            .map(|topic| (topic.id.clone(), wire::TopicHistory::Retrying))
            .collect();
        let since = topics
            .values()
            .filter_map(|topic| Some((topic.id.clone(), topic.last_active_ms?)))
            .collect();
        Self {
            unread,
            since,
            ..Self::default()
        }
    }

    pub(super) fn state(&self, topic: &str) -> Option<wire::TopicHistory> {
        self.unread.get(topic).copied()
    }

    /// The same, as the worker's check hears of it.
    pub(super) fn stands(&self, topic: &str) -> AppHistory {
        match self.state(topic) {
            None => AppHistory::Shown,
            Some(wire::TopicHistory::Retrying) if !self.opened.iter().any(|open| open == topic) => {
                AppHistory::Waits
            }
            Some(_) => AppHistory::Lacks,
        }
    }

    pub(super) fn missing(&self, topic: &str) -> bool {
        self.missing.contains(topic)
    }

    pub(super) fn was_read(&self, topic: &str) -> bool {
        self.read.contains(topic)
    }

    fn forget(&mut self, topic: &str) {
        self.missing.remove(topic);
        self.missing_before.remove(topic);
        self.unread.remove(topic);
        self.read.remove(topic);
        self.whole.remove(topic);
        self.since.remove(topic);
        self.goes_on.remove(topic);
        self.let_go.remove(topic);
        self.tails.remove(topic);
    }
}

impl State {
    /// The owner's Retry on a chat whose history could not be read: it reads
    /// `retrying` until the router reads it again. Whether the chat changed.
    pub(crate) fn retry_history(&mut self, topic: &str) -> bool {
        if self.histories.state(topic) != Some(wire::TopicHistory::Failed) {
            return false;
        }
        self.histories.retries.push(topic.to_owned());
        self.open_history(topic);
        self.show_history_state(topic, Some(wire::TopicHistory::Retrying))
    }

    /// A chat's history could not be read, or it has none to read. Whether what it says changed.
    pub(crate) fn set_history_failed(&mut self, topic: &str, failed: bool) -> bool {
        self.histories.read.remove(topic);
        self.show_history_state(topic, failed.then_some(wire::TopicHistory::Failed))
    }

    /// No worker has a chat's conversation any more.
    pub(crate) fn set_history_missing(&mut self, topic: &str) -> bool {
        self.histories.read.remove(topic);
        self.histories.missing_before.remove(topic);
        let said = self.show_history_state(topic, None);
        if !self.histories.missing.insert(topic.to_owned()) {
            return said;
        }
        let meta = self.persisted.topics.get(topic).cloned();
        if let Some(meta) = &meta {
            self.emit_topic(meta);
        }
        meta.is_some()
    }

    /// A chat's history was read and shows.
    pub(crate) fn set_history_read(&mut self, topic: &str) -> bool {
        let missed = self.histories.missing.remove(topic);
        self.histories.read.insert(topic.to_owned());
        let said = self.show_history_state(topic, None);
        if let Some(meta) = self.persisted.topics.get(topic).cloned().filter(|_| missed) {
            self.emit_topic(&meta);
        }
        said || missed
    }

    /// Something may be missing in a chat: its history is to be read again.
    pub(crate) fn set_history_lacking(&mut self, topic: &str) -> bool {
        self.histories.read.remove(topic);
        self.show_history_state(topic, Some(wire::TopicHistory::Retrying))
    }

    pub(crate) fn set_history_whole(&mut self, topic: &str, ms: i64) {
        self.histories.whole.insert(topic.to_owned(), ms);
    }

    pub(crate) fn set_history_goes_on(&mut self, topic: &str, goes_on: bool) {
        if goes_on {
            self.histories.goes_on.insert(topic.to_owned());
        } else {
            self.histories.goes_on.remove(topic);
        }
    }

    /// Until when a chat whose history was read shows everything.
    pub(crate) fn history_held(&self, topic: &str) -> Option<i64> {
        let Histories { read, whole, .. } = &self.histories;
        read.contains(topic)
            .then(|| whole.get(topic).copied().unwrap_or(0))
    }

    /// Until when an app that was here may have a chat's messages from an earlier process, or
    /// this one.
    pub(crate) fn history_since(&self, topic: &str) -> Option<i64> {
        let Histories { whole, since, .. } = &self.histories;
        let whole = whole.get(topic).filter(|whole| **whole > 0);
        whole.or_else(|| since.get(topic)).copied()
    }

    /// Whether a chat's history is still to be read.
    pub(crate) fn history_unread(&self, topic: &str) -> bool {
        self.histories.state(topic).is_some()
    }

    /// Whether a chat's transcript has messages from before those held here.
    pub(super) fn goes_on(&self, topic: &str) -> bool {
        let Histories {
            goes_on,
            let_go,
            read,
            ..
        } = &self.histories;
        goes_on.contains(topic) || let_go.contains(topic) && read.contains(topic)
    }

    /// A chat lets go of its oldest message.
    pub(super) fn let_go(&mut self, message: &wire::Message) {
        self.histories.rows_by_entry.remove(&message.id);
        self.copies.remove(&message.id);
        self.went_again.retain(|_, last| *last != message.id);
        if let Some(topic) = &message.topic
            && !self.histories.let_go.contains(topic)
        {
            self.histories.let_go.insert(topic.clone());
        }
    }

    /// Lets go of a deleted chat's messages.
    pub(crate) fn drop_messages(&mut self, topic: &str) {
        let gone = self.messages.remove(&Some(topic.to_owned()));
        for message in gone.into_iter().flatten() {
            self.histories.rows_by_entry.remove(&message.id);
            self.copies.remove(&message.id);
            self.went_again.retain(|_, last| *last != message.id);
        }
        self.histories.forget(topic);
    }

    /// Answers `request` from the transcript, as nothing held here is older. False when that
    /// has nothing more either.
    pub(super) fn want_page(&mut self, connection: u64, request: &wire::Older) -> bool {
        let Some(topic) = request.topic.as_deref() else {
            return false;
        };
        let before = request.before.parse::<u64>().unwrap_or(0);
        if before == 0 || !(self.goes_on(topic) || self.histories.state(topic).is_some()) {
            return false;
        }
        let id = self.next_id();
        self.histories.pages.push(Page {
            id,
            connection,
            request: request.clone(),
            before_ms: i64::try_from(before / 1000).unwrap_or(i64::MAX),
        });
        true
    }

    pub(crate) fn wanted_pages(&mut self) -> Vec<crate::HistoryPage> {
        let open = &self.open;
        self.histories
            .pages
            .retain(|page| open.contains(&page.connection));
        let pages = self.histories.pages.iter();
        pages
            .filter_map(|page| {
                Some(crate::HistoryPage {
                    id: page.id,
                    destination: self.destination(page.request.topic.as_deref())?,
                    before_ms: page.before_ms,
                })
            })
            .collect()
    }

    /// A wanted page's messages; the transcript goes on before `oldest`, if at all. One that has
    /// none the app lacks reads on.
    pub(super) fn page_read(
        &mut self,
        page: &crate::HistoryPage,
        mut messages: Vec<wire::Message>,
        oldest: Option<i64>,
    ) {
        let Some(at) = self
            .histories
            .pages
            .iter()
            .position(|held| held.id == page.id)
        else {
            return;
        };
        let before = self.histories.pages[at].request.before.parse().unwrap_or(0);
        // Read meanwhile, the chat's own messages come first.
        let request = &self.histories.pages[at].request;
        let held = self.messages.get(&request.topic).into_iter().flatten();
        if held.map(order_key).any(|at| at < before) {
            let page = self.histories.pages.remove(at);
            if let Some(result) = self.older(page.connection, page.request) {
                self.reply(page.connection, result);
            }
            return;
        }
        messages.retain(|message| order_key(message) < before);
        messages.sort_by_key(order_key);
        if let Some(oldest) = oldest
            && messages.is_empty()
        {
            let held = &mut self.histories.pages[at];
            held.before_ms = oldest.min(held.before_ms - 1);
            return;
        }
        let Page {
            connection,
            request,
            ..
        } = self.histories.pages.remove(at);
        let limit = older_limit(&request);
        let more = oldest.is_some() || messages.len() > limit;
        let messages = messages.split_off(messages.len().saturating_sub(limit));
        let copies = self.copies_beside(&request.topic, &messages);
        let mut result = older_result(request, messages, more);
        note_copies(&mut result, copies);
        self.reply(connection, result);
    }

    /// The router reads a chat's history: one with nothing to show says so.
    pub(crate) fn set_history_reading(&mut self, topic: &str) -> bool {
        let shows = self
            .messages
            .get(&Some(topic.to_owned()))
            .is_some_and(|messages| !messages.is_empty());
        !shows
            && self.histories.state(topic).is_none()
            && !self.histories.missing(topic)
            && self.show_history_state(topic, Some(wire::TopicHistory::Retrying))
    }

    /// As a router starts: only the chats `waiting` have a history still to be read, and each of
    /// them has. One last said to have none is looked for again, and one said to be gone keeps
    /// saying so meanwhile.
    pub(crate) fn set_histories_waiting(&mut self, waiting: &HashSet<&str>) {
        let missing = self.histories.missing.iter();
        let missing = missing.filter(|topic| waiting.contains(topic.as_str()));
        self.histories.missing_before = missing.cloned().collect();
        for topic in waiting {
            let there = self.persisted.topics.get(*topic);
            if there.is_some_and(|topic| !topic.deleted)
                && self.histories.state(topic).is_none()
                && !self.histories.missing(topic)
            {
                self.show_history_state(topic, Some(wire::TopicHistory::Retrying));
            }
        }
        let settled: Vec<String> = self
            .histories
            .unread
            .keys()
            .filter(|topic| !waiting.contains(topic.as_str()))
            .cloned()
            .collect();
        for topic in settled {
            self.show_history_state(&topic, None);
        }
    }

    fn show_history_state(&mut self, topic: &str, state: Option<wire::TopicHistory>) -> bool {
        if state.is_some() {
            self.histories.missing.remove(topic);
        }
        if self.histories.state(topic) == state {
            return false;
        }
        match state {
            Some(state) => self.histories.unread.insert(topic.to_owned(), state),
            None => self.histories.unread.remove(topic),
        };
        let Some(meta) = self.persisted.topics.get(topic).cloned() else {
            return false;
        };
        self.emit_topic(&meta);
        true
    }

    /// Whether only the newest message of a chat's transcript is kept, last written to at `ms`:
    /// memory and apps have no room for every message of every chat there ever was.
    pub(super) fn tail_only(&self, topic: &str, ms: i64) -> bool {
        let recent = crate::app_devices::now_ms() - RECENT_MS;
        let Some(meta) = self.persisted.topics.get(topic) else {
            return false;
        };
        let shows = self.messages.get(&Some(topic.to_owned()));
        let shown = |shown: &Option<String>| shown.as_deref() == Some(topic);
        ms < recent
            && meta.last_active_ms.unwrap_or(meta.created_ms) < recent
            && !meta.unread.iter().any(|id| *id > meta.read)
            && shows.is_none_or(VecDeque::is_empty)
            && !self.histories.opened.iter().any(|open| open == topic)
            && !self.foreground.values().any(|claim| shown(&claim.topic))
    }

    pub(super) fn set_tail(&mut self, topic: &str) {
        self.histories.tails.insert(topic.to_owned());
        self.histories.goes_on.insert(topic.to_owned());
    }

    /// An app shows `topic`: its history is read before any other's, whole. Whether it waits
    /// for it. One said to be gone is looked for once by each router: it may be back.
    pub(crate) fn open_history(&mut self, topic: &str) -> bool {
        let gone = self.histories.missing_before.remove(topic) && self.histories.missing(topic);
        if self.histories.tails.remove(topic) || gone {
            self.set_history_lacking(topic);
        }
        if self.histories.state(topic).is_none() {
            return false;
        }
        let opened = &mut self.histories.opened;
        if opened.last().is_some_and(|last| last == topic) {
            return true;
        }
        opened.retain(|open| open != topic);
        opened.push(topic.to_owned());
        if opened.len() > MAX_OPENED {
            opened.remove(0);
        }
        true
    }

    /// The chats an app opened that still wait for their history, the latest first.
    pub(crate) fn opened_histories(&mut self) -> Vec<Destination> {
        let Histories { opened, unread, .. } = &mut self.histories;
        opened.retain(|topic| unread.contains_key(topic));
        let opened = self.histories.opened.iter().rev();
        opened
            .filter_map(|topic| self.destination(Some(topic)))
            .collect()
    }

    /// Whether the chat has something unread, or words of the owner that wait here: queued for
    /// after the turn, or not taken by the router yet.
    pub(crate) fn owner_not_done(&self, chat: &Destination) -> bool {
        let topic = chat.thread.as_deref().and_then(|topic| self.topic(topic));
        topic.is_some_and(|topic| {
            let mut incoming = self.incoming.iter();
            topic.unread.iter().any(|id| *id > topic.read)
                || (self.queues.get(&topic.id)).is_some_and(|queue| !queue.is_empty())
                || self.flights.contains_key(&topic.id)
                || incoming
                    .any(|update| self.topic_key_of(update).flatten().as_ref() == Some(&topic.id))
        })
    }

    /// The chats without their history, the last active first, before the rest those with
    /// something unread and those active within `RECENT_MS`: how many those are.
    pub(crate) fn unread_histories(&self, now_ms: i64) -> (Vec<Destination>, usize) {
        let active = |topic: &TopicMeta| topic.last_active_ms.unwrap_or(topic.created_ms);
        let soon = |topic: &TopicMeta| {
            topic.unread.iter().any(|id| *id > topic.read) || active(topic) > now_ms - RECENT_MS
        };
        let mut unread: Vec<(bool, i64, Destination)> = self
            .histories
            .unread
            .keys()
            .chain(&self.histories.missing)
            .filter(|topic| !self.hidden(topic))
            .filter_map(|topic| self.persisted.topics.get(topic))
            .filter_map(|topic| {
                let destination = self.destination(Some(&topic.id))?;
                Some((soon(topic), active(topic), destination))
            })
            .collect();
        unread.sort_by_key(|(soon, active, _)| std::cmp::Reverse((*soon, *active)));
        let count = unread.iter().take_while(|(soon, ..)| *soon).count();
        let unread = unread.into_iter().map(|(.., destination)| destination);
        (unread.collect(), count)
    }

    /// The chats whose Retry the router takes now.
    pub(crate) fn take_history_retries(&mut self) -> Vec<Destination> {
        std::mem::take(&mut self.histories.retries)
            .into_iter()
            .filter_map(|topic| self.destination(Some(&topic)))
            .collect()
    }

    /// The IDs a chat shows, its own and those of the entries its live messages stand for.
    pub(super) fn shown_ids(&self, topic: &Option<String>) -> HashSet<String> {
        let messages = self.messages.get(topic).into_iter().flatten();
        messages
            .flat_map(|message| {
                let copies = self.copies.get(&message.id);
                let copies = copies.into_iter().flat_map(|copies| copies.ids());
                copies.chain([message.id.as_str()]).map(str::to_owned)
            })
            .collect()
    }

    /// The entries the owner's messages stand for that say what one of `messages` says, by those
    /// messages: an app that holds one would take that other for its entry.
    pub(super) fn copies_beside(
        &self,
        topic: &Option<String>,
        messages: &[wire::Message],
    ) -> BTreeMap<String, String> {
        let entries = messages.iter().filter(|message| message.history);
        let said: HashSet<&String> = entries.flat_map(|message| &message.same).collect();
        let own = self.messages.get(topic).into_iter().flatten();
        own.filter(|message| message.from == Sender::Owner && !message.history)
            .filter(|message| message.same.iter().any(|key| said.contains(key)))
            .filter_map(|message| Some((message.id.clone(), message.copy_of.clone()?)))
            .collect()
    }

    /// The owner's messages that stand for one of `entries` recorded before them, as by a clock
    /// that is behind, and that one: it may be of the same words said just before, so they are
    /// judged again with all that is recorded now.
    pub(super) fn judge_again(
        &mut self,
        topic: &Option<String>,
        entries: &HashSet<u64>,
    ) -> Vec<(String, String)> {
        let messages = self.messages.get(topic).into_iter().flatten();
        let own = messages.filter(|message| !message.history && message.from == Sender::Owner);
        let early: Vec<(String, String)> = own
            .filter_map(|message| {
                let entry = self.copies.get(&message.id)?.ids().next()?;
                let at: u64 = entry.parse().ok()?;
                let early = (at / 1000) < message.ts.max(0) as u64 && entries.contains(&at);
                early.then(|| (message.id.clone(), entry.to_owned()))
            })
            .collect();
        for (id, _) in &early {
            self.copies.remove(id);
        }
        early
    }

    /// Tells the apps which of those `judged` again stand for another entry now; the entries they
    /// stood for before.
    pub(super) fn judged(
        &mut self,
        topic: &Option<String>,
        judged: Vec<(String, String)>,
    ) -> HashSet<String> {
        let mut freed = HashSet::new();
        for (id, before) in judged {
            let entry = self.copies.get(&id).and_then(|copies| copies.ids().next());
            let entry = entry.map(str::to_owned);
            if entry.as_ref() == Some(&before) {
                continue;
            }
            if let Some(message) = self.message_mut(topic, &id) {
                message.copy_of = entry;
                self.emit_edit(topic, &id);
            }
            freed.insert(before);
        }
        freed
    }

    /// The owner's messages of a chat not found to stand for an entry yet.
    pub(super) fn own_unsettled(&self, topic: &Option<String>) -> Vec<String> {
        let messages = self.messages.get(topic).into_iter().flatten();
        let own = messages.filter(|m| m.from == Sender::Owner && !m.history && m.copy_of.is_none());
        own.map(|message| message.id.clone()).collect()
    }

    /// Tells the apps which entry each of `own` stands for since, where the chat holds another of
    /// the same words they may have taken it for; a frame of `batch` says it by itself.
    pub(super) fn tell_settled(
        &mut self,
        topic: &Option<String>,
        own: Vec<String>,
        batch: &[wire::Message],
    ) {
        if own.is_empty() {
            return;
        }
        let said = self.copies_beside(topic, batch);
        let messages = || self.messages.get(topic).into_iter().flatten();
        let again = |own: &wire::Message| {
            let mut entries = messages().filter(|message| message.history);
            entries.any(|entry| entry.same.iter().any(|key| own.same.contains(key)))
        };
        let settled = messages().filter(|message| {
            own.contains(&message.id) && message.copy_of.is_some() && again(message)
        });
        let settled = settled.map(|message| message.id.clone());
        let settled: Vec<String> = settled.filter(|id| !said.contains_key(id)).collect();
        for id in settled {
            self.emit_edit(topic, &id);
        }
    }

    /// Those of `entries`, a transcript's messages, that no live message of the chat stands
    /// for; each live one takes its own.
    pub(super) fn unpaired(
        &mut self,
        topic: &Option<String>,
        entries: Vec<wire::Message>,
    ) -> Vec<wire::Message> {
        let live: Vec<Shown> = self
            .messages
            .get(topic)
            .into_iter()
            .flatten()
            .filter(|message| !message.history && !message.same.is_empty() && in_a_turn(message))
            .map(shown)
            .collect();
        let mut copies: Vec<Copies> = live
            .iter()
            .map(|message| self.copies.get(message.id).cloned().unwrap_or_default())
            .collect();
        let paired = pair(
            &entries.iter().map(shown).collect::<Vec<_>>(),
            &live,
            &mut copies,
            EARLY_MS,
        );
        let held = live.iter().map(|message| message.id.to_owned());
        let held: Vec<_> = held
            .zip(copies)
            .filter(|(_, held)| !held.is_empty())
            .collect();
        // Its entry goes with it from now on, to the apps that get it whole.
        for (id, copies) in &held {
            if let Some(message) = self.message_mut(topic, id)
                && message.format != TextFormat::Progress
                && message.copy_of.is_none()
            {
                message.copy_of = copies.ids().next().map(str::to_owned);
            }
        }
        self.copies.extend(held);
        let entries = entries.into_iter().zip(paired);
        entries
            .filter_map(|(message, paired)| paired.is_none().then_some(message))
            .collect()
    }

    /// The owner's messages of a chat name the rows of the entries they stand for, `rows`: what is
    /// sent where no bridge tells the log of it has no other name for its row. Those named so now.
    pub(super) fn name_rows_of_entries(
        &mut self,
        topic: &Option<String>,
        rows: &HashMap<String, GivenRow>,
    ) -> Vec<String> {
        let messages = self.messages.get(topic).into_iter().flatten();
        let own = messages.filter(|m| m.from == Sender::Owner && !m.history);
        let named: Vec<(String, GivenRow)> = own
            .filter_map(|message| {
                let mut entries = self.copies.get(&message.id)?.ids();
                let row = entries.find_map(|entry| rows.get(entry))?;
                may_be(message, row).then(|| (message.id.clone(), row.clone()))
            })
            .collect();
        let named = named.into_iter();
        named
            .filter(|(id, row)| self.name_row_of_entry(topic, id, row))
            .map(|(id, _)| id)
            .collect()
    }

    /// The same of one message; a name its send got stays. Whether it has another now.
    pub(super) fn name_row_of_entry(
        &mut self,
        topic: &Option<String>,
        id: &str,
        row: &GivenRow,
    ) -> bool {
        let by_entry = self.histories.rows_by_entry.contains(id);
        let named = self.message_mut(topic, id).is_some_and(|message| {
            (message.sources.is_empty() || by_entry) && !message.sources.contains(&row.source)
        });
        if named {
            self.histories.rows_by_entry.insert(id.to_owned());
            self.input_row(topic, id, Some(row));
        }
        named
    }

    /// An agent's live message takes the place of the transcript entries it stands for. The
    /// owner's never does: it is here before its agent records it.
    pub(super) fn stand_for(&mut self, topic: &Option<String>, id: &str) {
        let Some(messages) = self.messages.get(topic) else {
            return;
        };
        let Some(live) = messages.iter().rev().find(|message| message.id == id) else {
            return;
        };
        if live.history || live.from != Sender::Agent || live.same.is_empty() {
            return;
        }
        let mut copies = self.copies.get(id).cloned().unwrap_or_default();
        let mut gone = HashSet::new();
        if let Some(entry) = &live.copy_of {
            if !copies.has(entry) {
                copies.add(&live.same, entry);
                gone.insert(entry.clone());
            }
        } else {
            let entries: Vec<Shown> = messages
                .iter()
                .filter(|message| message.history && copies.free(&live.same, &message.same))
                .map(shown)
                .collect();
            let paired = pair(
                &entries,
                &[shown(live)],
                std::slice::from_mut(&mut copies),
                0,
            );
            let paired = entries.iter().zip(paired);
            let paired = paired.filter(|(_, live)| live.is_some());
            gone.extend(paired.map(|(entry, _)| entry.id.to_owned()));
        }
        if copies.is_empty() {
            return;
        }
        self.copies.insert(id.to_owned(), copies);
        if !gone.is_empty()
            && let Some(messages) = self.messages.get_mut(topic)
        {
            messages.retain(|message| !(message.history && gone.contains(&message.id)));
        }
    }

    /// Whether the chat has messages from before `batch`, held here or in its transcript.
    pub(super) fn before(&self, topic: &Option<String>, batch: &[wire::Message]) -> bool {
        let first = batch.first().map(order_key);
        let held = self.messages.get(topic).and_then(VecDeque::front);
        held.zip(first)
            .is_some_and(|(held, first)| order_key(held) < first)
            || topic.as_deref().is_some_and(|topic| self.goes_on(topic))
    }

    /// Whether the chat holds messages after `first`, not of `batch`, that a snapshot of it
    /// leaves out.
    pub(super) fn between(&self, topic: &Option<String>, batch: &[wire::Message]) -> bool {
        let Some(first) = batch.first().map(order_key) else {
            return false;
        };
        let brought: HashSet<&str> = batch.iter().map(|message| message.id.as_str()).collect();
        let messages = self.messages.get(topic).into_iter().flatten().rev();
        let mut others = messages.filter(|message| !brought.contains(message.id.as_str()));
        others
            .nth(SNAPSHOT_MESSAGES)
            .is_some_and(|message| order_key(message) > first)
    }

    /// Whether the chat holds another message with a content key of `message`'s.
    pub(super) fn says_again(&self, message: &wire::Message) -> bool {
        let messages = self.messages.get(&message.topic);
        messages.into_iter().flatten().any(|held| {
            held.id != message.id && held.same.iter().any(|key| message.same.contains(key))
        })
    }

    /// `events` for a device that said what it holds in its hello: without the transcript
    /// history it `known`s, which a chat read after a restart would send it again. What an agent
    /// is told and says as it happens always goes.
    pub(crate) fn without_known(
        &self,
        events: Vec<Arc<String>>,
        known: &Known,
    ) -> Vec<Arc<String>> {
        if known.is_empty() {
            return events;
        }
        events
            .into_iter()
            .filter_map(|event| self.lacked(event, known))
            .collect()
    }

    /// `frame` for the device that `known`s these: a page of earlier messages goes whole, those
    /// that say what another it shows live says without their content keys. That one's own entry
    /// was kept from the device, which would take the page's for it. One that begins in what the
    /// device holds whole says so (`joined`).
    pub(crate) fn page_without_known(&self, mut frame: Value, known: &Known) -> Value {
        if frame["type"] != "older_result" {
            return frame;
        }
        let topic = frame["topic"].as_str().map(str::to_owned);
        let conversation = self.known_conversation(topic.as_deref());
        let texts = known.texts(&conversation);
        let page = Vec::<wire::Message>::deserialize(&frame["messages"]).unwrap_or_default();
        let says = |message: &wire::Message| message.same.iter().any(|key| texts.says(key));
        if !texts.exact || !texts.any() {
            return frame;
        }
        let brought: HashSet<&str> = page.iter().map(|message| message.id.as_str()).collect();
        let held = self.messages.get(&topic).into_iter().flatten();
        let mut all: Vec<&wire::Message> = held
            .filter(|message| !brought.contains(message.id.as_str()))
            .chain(&page)
            .collect();
        all.sort_by_key(|message| order_key(message));
        let overlap = known.overlap(&conversation, all.into_iter(), frame["more"] == true);
        for (at, message) in page.iter().enumerate() {
            if message.history && says(message) && !overlap.holds(message) {
                frame["messages"][at]["same"] = json!([]);
            }
        }
        if overlap.meets(page.iter()) {
            frame["joined"] = json!(true);
        }
        frame
    }

    fn lacked(&self, event: Arc<String>, known: &Known) -> Option<Arc<String>> {
        // A quote within a message's text is escaped, so this is the frame's own type.
        if !event.contains("\"type\":\"messages\"") {
            return Some(event);
        }
        let Ok(mut frame) = serde_json::from_str::<Value>(&event) else {
            return Some(event);
        };
        let catch_up = frame["catch_up"] == true;
        let topic = frame["messages"][0]["topic"].as_str().map(str::to_owned);
        let conversation = self.known_conversation(topic.as_deref());
        let texts = known.texts(&conversation);
        let overlap = if catch_up || texts.exact {
            let goes_on = topic.as_deref().is_some_and(|topic| self.goes_on(topic));
            let messages = self.messages.get(&topic).into_iter().flatten();
            known.overlap(&conversation, messages, goes_on)
        } else {
            texts
        };
        let messages = frame["messages"].as_array_mut()?;
        let sent = messages.len();
        messages.retain(|message| !overlap.has(message["id"].as_str().unwrap_or_default()));
        if messages.is_empty() {
            return None;
        }
        let mut changed = messages.len() != sent;
        for message in messages {
            let keys = message["same"].as_array().into_iter().flatten();
            let mut keys = keys.filter_map(Value::as_str);
            if (overlap.joined || overlap.exact || !catch_up) && keys.any(|key| overlap.says(key)) {
                message["same"] = json!([]);
                changed = true;
            }
        }
        if catch_up && overlap.joined {
            frame["joined"] = json!(true);
            changed = true;
        }
        Some(if changed {
            Arc::new(frame.to_string())
        } else {
            event
        })
    }
}

/// Adds to a frame of messages what others stand for (`copies`), if any.
pub(super) fn note_copies(frame: &mut Value, copies: BTreeMap<String, String>) {
    if !copies.is_empty() {
        frame["copies"] = json!(copies);
    }
}

/// Whether the owner's `message` may be what became `row`: not while it waits and the row was there
/// before it, as the same words typed in the terminal.
pub(super) fn may_be(message: &wire::Message, row: &GivenRow) -> bool {
    message.receipt != Some(wire::Receipt::Waiting) || row.ts_ms >= message.ts
}

/// Whether a message may be in its agent's transcript: not one of the owner's that was
/// refused, cancelled or dropped.
pub(super) fn in_a_turn(message: &wire::Message) -> bool {
    message.outcome != Some(wire::Outcome::Rejected)
        && !matches!(
            message.receipt,
            Some(wire::Receipt::Cancelled | wire::Receipt::Dropped)
        )
}

fn shown(message: &wire::Message) -> Shown<'_> {
    Shown {
        id: &message.id,
        from: message.from,
        format: message.format,
        ts: message.ts,
        same: &message.same,
    }
}
