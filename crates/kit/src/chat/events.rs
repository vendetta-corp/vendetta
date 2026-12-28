//! Snapshot, backfill gap, and live event application for [`super::Chat`].

use super::Chat;
use super::log::newest_unnamed;
use super::messages::retopic;
use super::state::{
    Effect, Pinned, ROOT, applied, awaiting_key, brings_alert, each, id, key, messages_of,
    read_list, sent, seq_of, sort_key, text,
};
use crate::models::{Delivery, Message, Sender, Topic};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use vendetta_app_wire as wire;
use vendetta_app_wire::copies::Copies;

/// Whether nothing said before `m` is missing where it is held: a live message, the owner's too,
/// may come before what was said earlier elsewhere, and from `early` on others may be missing
/// between any two.
fn settles(m: &Message, early: Option<&(u64, bool)>) -> bool {
    let early = early.is_some_and(|(at, _)| sort_key(m) >= *at);
    sent(m) && !early && m.history
}

/// A secret request's card that ended without a word on how.
fn close_secret(message: &mut Message) {
    if let Some(secret) = message.secret.as_mut() {
        secret.decision.get_or_insert(wire::SecretDecision {
            state: wire::SecretState::Closed,
            scope: None,
            vault: None,
        });
    }
}

impl Chat {
    /// Keeps what is `held` of a chat the server lists no more until one with its key claims it;
    /// without a key none can, but the owner's own are not lost.
    fn set_aside(&mut self, k: &str, topic: Option<&Topic>, held: Vec<Message>) {
        let key = topic.and_then(|t| t.fleet_key.clone()).or_else(|| {
            let own = held.iter().any(|m| m.is_unconfirmed() || m.keeps());
            own.then(|| format!("#{k}"))
        });
        let Some(key) = key.filter(|_| !held.is_empty()) else {
            return;
        };
        if let Some(topic) = topic {
            let titles = &mut self.state.unclaimed_titles;
            titles.insert(key.clone(), topic.title.clone());
            if let Some(unnamed) = topic.unnamed {
                self.state.unclaimed_unnamed.insert(key.clone(), unnamed);
            }
        }
        self.changes.unplaced = true;
        self.state.unclaimed.entry(key).or_default().extend(held);
    }

    pub(super) fn apply_snapshot(&mut self, frame: &Value) -> Vec<Effect> {
        let (Some(epoch), Some(seq)) = (text(frame, "epoch"), seq_of(frame)) else {
            return vec![];
        };
        let restarted = epoch != self.state.epoch;
        let queues: BTreeMap<String, wire::Queue> = each::<wire::Queue>(frame.get("queues"))
            .into_iter()
            .map(|q| (q.topic.clone(), q))
            .collect();
        if restarted {
            // Items the old server still held were never sent: it would have removed them.
            for (topic, old) in &self.state.queues {
                if !old.items.is_empty() && !queues.contains_key(topic) {
                    self.state
                        .dropped
                        .entry(topic.clone())
                        .or_default()
                        .extend(old.items.iter().cloned());
                    self.changes.dropped = true;
                }
            }
        }
        self.state.queues = queues;
        self.changes.queues = true;
        self.state.progress = each::<wire::AgentProgress>(frame.get("progress"))
            .into_iter()
            .filter_map(|p| Some((p.topic, p.progress?)))
            .collect();
        self.changes.progress = true;
        self.state.epoch = epoch;
        self.state.seq = seq;
        if let Some(device) = text(frame, "device") {
            self.state.device = Some(device);
        }
        if let Some(features) = frame
            .get("features")
            .and_then(|f| wire::Features::deserialize(f).ok())
        {
            self.state.features.apply(features);
        }
        self.state.groups = each::<wire::Group>(frame.get("groups"))
            .into_iter()
            .map(|g| (g.id.clone(), g))
            .collect();
        self.changes.groups = true;
        let mut topics = BTreeMap::new();
        for wire in each::<wire::Topic>(frame.get("topics")) {
            let mut topic = Topic::from_wire(wire);
            self.carry(&mut topic);
            topics.insert(topic.id.clone(), topic);
        }
        self.changes
            .topics
            .extend(self.state.topics.keys().cloned());
        self.changes.topics.extend(topics.keys().cloned());
        // Topics missing from a snapshot were deleted on the server, but for one
        // it names by another id (`fleet_key`): its messages move to that chat, since
        // the `known` the hello listed kept them out of this snapshot. One it names by
        // no key yet (a just-started coordinator learns a chat's key after its
        // snapshot) keeps them until a `topic` names that key.
        let by_fleet_key: HashMap<&str, &str> = topics
            .values()
            .filter_map(|t| Some((t.fleet_key.as_deref()?, t.id.as_str())))
            .collect();
        let gone: Vec<String> = self
            .state
            .messages
            .keys()
            .filter(|k| k.as_str() != ROOT && !topics.contains_key(*k))
            .cloned()
            .collect();
        let mut moved = Vec::new();
        let mut joined_by = Vec::new();
        for k in gone {
            let to = self
                .state
                .topics
                .get(&k)
                .and_then(|t| t.fleet_key.as_deref())
                .and_then(|fleet_key| by_fleet_key.get(fleet_key))
                .map(|to| (*to).to_owned());
            let held = self.state.messages.remove(&k).unwrap_or_default();
            let unnamed = self.state.topics.get(&k).and_then(|t| t.unnamed);
            if let Some(to) = to {
                joined_by.push((to.clone(), (unnamed, newest_unnamed(&held))));
                moved.extend(retopic(held, &to));
            } else {
                let topic = self.state.topics.get(&k).cloned();
                self.set_aside(&k, topic.as_ref(), held);
            }
            self.changes.chat(&k).reordered = true;
        }
        for (fleet_key, to) in &by_fleet_key {
            if let Some((held, unnamed)) = self.claim(fleet_key) {
                joined_by.push(((*to).to_owned(), unnamed));
                moved.extend(retopic(held, to));
            }
        }
        (self.state.unswitched).retain(|k| topics.contains_key(k));
        for topic in topics.values() {
            self.switches(topic);
        }
        self.state.topics = topics;
        let topics = &self.state.topics;
        (self.logged).retain(|k, _| topics.get(k).is_some_and(|topic| topic.log.is_some()));
        self.state.lines = each::<wire::ChatLine>(frame.get("lines"))
            .into_iter()
            .map(|line| (line.topic.clone(), line))
            .collect();
        for (to, unnamed) in joined_by {
            self.joins(&to, unnamed);
        }
        self.upsert_all(moved);
        let logged: Vec<String> = self.state.topics.keys().cloned().collect();
        for k in logged {
            self.names_rows_from_here(&k);
        }
        let root_read = text(frame, "root_read")
            .and_then(|r| r.parse().ok())
            .unwrap_or(0);
        self.state.root_read = self.state.root_read.max(root_read);
        let messages = messages_of(frame.get("messages"));
        // A chat whose snapshot starts after the newest message held here has
        // a gap the server can fill: what came between.
        let older: BTreeSet<String> = each::<String>(frame.get("older")).into_iter().collect();
        // Where what is held here reaches into what the server holds, nothing is missing.
        let mut joined: BTreeSet<String> =
            each::<String>(frame.get("joined")).into_iter().collect();
        let topics = &self.state.topics;
        let early = self.state.early.keys();
        let early: Vec<String> = early.filter(|k| !unread(topics, k)).cloned().collect();
        joined.retain(|k| !early.contains(k));
        let mut oldest: BTreeMap<&str, (u64, &str)> = BTreeMap::new();
        for m in messages.iter().filter(|m| sent(m)) {
            let k = m.topic.as_deref().unwrap_or(ROOT);
            let at = (sort_key(m), m.id.as_str());
            oldest
                .entry(k)
                .and_modify(|oldest| *oldest = at.min(*oldest))
                .or_insert(at);
        }
        let oldest: Vec<(String, u64, String)> = oldest
            .into_iter()
            .filter(|(k, _)| older.contains(*k))
            .map(|(k, (at, id))| (k.to_owned(), at, id.to_owned()))
            .collect();
        // Nor where one it carries is held here already.
        let mut held = self.settled_in(&messages);
        held.retain(|k| !early.contains(k));
        // Chats the server holds nothing more of have no gap left to fill; of one whose
        // history it has yet to read, it can't say.
        let topics = &self.state.topics;
        self.state
            .gaps
            .retain(|k, _| older.contains(k) || unread(topics, k));
        let gaps = &self.state.gaps;
        self.state.gap_ends.retain(|k, _| gaps.contains_key(k));
        self.state.unsure.retain(|k| gaps.contains_key(k));
        // Of a chat whose history the server has yet to read, what it said before holds.
        let topics = &self.state.topics;
        let mut older = older;
        older.extend(
            self.state
                .older
                .iter()
                .filter(|k| unread(topics, k))
                .cloned(),
        );
        self.state.older = older;
        self.state.list = read_list(frame.get("list"));
        self.changes.list = true;
        self.state.pinned = Pinned::read(frame.get("pinned"));
        self.changes.pinned = true;
        // A server from before `waiting` says it only of what the snapshot carries: of a
        // chat it holds more of, the messages from its oldest one on.
        let unsaid: HashMap<String, u64> = match frame.get("waiting") {
            Some(_) => HashMap::new(),
            None => {
                let from = |k: &String| {
                    let brought = messages.iter().filter(|m| key(m.topic.as_deref()) == *k);
                    brought.map(sort_key).min().unwrap_or(u64::MAX)
                };
                let older = self.state.older.iter();
                older.map(|k| (k.clone(), from(k))).collect()
            }
        };
        // The snapshot's own messages say so themselves.
        let mut waiting = each::<wire::MessageReceipt>(frame.get("waiting"));
        let brought = messages.iter().filter(|m| waits(m));
        waiting.extend(brought.map(|m| wire::MessageReceipt {
            topic: m.topic.clone(),
            id: m.id.clone(),
            receipt: m.receipt,
            cancellable: m.cancellable,
            reason: m.reason.clone(),
        }));
        self.came_early(&messages);
        let carried: BTreeSet<String> = messages.iter().map(|m| m.id.clone()).collect();
        // Read whole, revisions included.
        self.upsert_all(messages);
        // A snapshot carries every card that waits in the root chat: one it lacks has ended.
        let ended: Vec<String> = crate::secret_card::waiting(self.list(ROOT))
            .into_iter()
            .filter(|m| !carried.contains(&m.id))
            .map(|m| m.id.clone())
            .collect();
        for id in ended {
            self.update(None, &id, |m| {
                m.buttons.clear();
                close_secret(m);
            });
        }
        let mut noted = BTreeSet::new();
        for (k, at, id) in oldest {
            self.reach(&k, at, id.clone());
            if !joined.contains(&k) && !held.contains(&k) {
                self.note_gap(&k, at, id);
                noted.insert(k);
            }
        }
        for k in early {
            if noted.contains(&k) {
                self.unsure(&k);
                self.state.early.remove(&k);
            } else {
                self.doubt(&k);
            }
        }
        self.settle_waiting(&waiting, &unsaid);
        let gaps: Vec<(String, u64)> = self
            .state
            .gaps
            .iter()
            .map(|(k, o)| (k.clone(), *o))
            .collect();
        gaps.into_iter()
            .flat_map(|(k, boundary)| self.fill_gap(&k, boundary))
            .collect()
    }

    /// Shows as waiting the messages the snapshot lists (`waiting`), and no
    /// others: what this server doesn't follow it would never settle, and it
    /// stays in its chat without a word on its delivery. `unsaid` names the
    /// chats it says nothing of before a message, which stay as they are.
    fn settle_waiting(&mut self, listed: &[wire::MessageReceipt], unsaid: &HashMap<String, u64>) {
        let still: HashMap<(&str, &str), &wire::MessageReceipt> = listed
            .iter()
            .map(|w| ((w.topic.as_deref().unwrap_or(ROOT), w.id.as_str()), w))
            .collect();
        for (k, list) in &mut self.state.messages {
            let from = unsaid.get(k).copied().unwrap_or(0);
            let said = |m: &&mut Message| m.from == Sender::Owner && sort_key(m) >= from;
            for m in list.iter_mut().filter(said) {
                let waits = still.get(&(k.as_str(), m.id.as_str())).copied();
                if settle(m, waits) {
                    let change = self.changes.messages.entry(k.clone()).or_default();
                    change.updated.insert(m.id.clone());
                }
            }
        }
        for m in self.state.unclaimed.values_mut().flatten() {
            self.changes.unplaced |= settle(m, None);
        }
    }

    /// The oldest message of chat `k` read so far after `boundary`, to ask before.
    fn frontier(&self, k: &str, boundary: u64) -> Option<String> {
        self.first_after(k, boundary).map(|(_, id)| id)
    }

    fn first_after(&self, k: &str, boundary: u64) -> Option<(u64, String)> {
        let held = self.state.messages.get(k).into_iter().flatten();
        held.filter(|m| sent(m))
            .map(|m| (sort_key(m), &m.id))
            .chain(self.state.reached.get(k).map(|(at, id)| (*at, id)))
            .filter(|(at, _)| *at > boundary)
            .min()
            .map(|(at, id)| (at, id.clone()))
    }

    /// Takes one message told as it happens. An edit may bring one from before all that is held,
    /// where the chat goes on: what is between the two is asked for.
    fn take(&mut self, message: Message) -> Vec<Effect> {
        let k = key(message.topic.as_deref());
        let at = sort_key(&message);
        let own = |m: &Message| m.client_id.is_some() && m.client_id == message.client_id;
        let held = |m: &Message| m.id == message.id || own(m);
        let first = self.first_after(&k, 0).filter(|(first, _)| {
            at < *first
                && sent(&message)
                && !message.is_hidden()
                && self.state.older.contains(&k)
                && !self.list(&k).iter().any(held)
        });
        self.came_early(std::slice::from_ref(&message));
        self.upsert_all(vec![message]);
        let Some(first) = first else {
            return vec![];
        };
        // One not filled yet lies after it.
        self.unsure(&k);
        self.state.gaps.insert(k.clone(), at);
        self.state.gap_ends.entry(k.clone()).or_insert(first);
        self.fill_gap(&k, at)
    }

    /// Notes how far back what the server brought of chat `k` goes, to its message `id`, when the
    /// chat doesn't hold that one, so what came before it can still be asked for.
    fn reach(&mut self, k: &str, at: u64, id: String) {
        if !self.list(k).iter().any(|m| m.id == id) {
            self.state.reached.insert(k.to_owned(), (at, id));
        }
    }

    /// The chats of `messages` of which one is held here that nothing before is missing of.
    fn settled_in(&self, messages: &[Message]) -> BTreeSet<String> {
        let (mut settled, mut lacking) = (BTreeSet::new(), BTreeSet::new());
        for m in messages {
            let k = key(m.topic.as_deref());
            if lacking.contains(&k) || settled.contains(&k) {
                continue;
            }
            let holds = |held: &&Message| held.id == m.id || held.copies.has(&m.id);
            let early = self.state.early.get(&k);
            match self.list(&k).iter().find(holds) {
                Some(held) if settles(held, early) => settled.insert(k),
                // One before those held is missing: so may be others.
                None if m.history => lacking.insert(k),
                _ => false,
            };
        }
        settled
    }

    /// The server brings chat `k`'s messages from `oldest` on, and it goes on before them: what
    /// came between those and the ones held here is missing.
    fn note_gap(&mut self, k: &str, oldest: u64, id: String) {
        let held = self.state.messages.get(k).into_iter().flatten();
        let before = held.filter(|m| sent(m) && sort_key(m) < oldest);
        let early = self.state.early.get(k);
        let settled = |m: &Message| (settles(m, early).then(|| sort_key(m)), sort_key(m));
        let (settled, held): (Vec<_>, Vec<_>) = before.map(settled).unzip();
        // Holding live ones alone, what is missing may be between any of them.
        let settled = settled.into_iter().flatten().max();
        if let Some(held) = settled.or_else(|| held.into_iter().min()) {
            // Another not filled yet lies before it.
            if self
                .state
                .gap_ends
                .get(k)
                .is_none_or(|(end, _)| *end != oldest)
            {
                self.unsure(k);
            }
            let boundary = self.state.gaps.get(k).map_or(held, |&at| at.min(held));
            self.state.gaps.insert(k.to_owned(), boundary);
            self.state.gap_ends.insert(k.to_owned(), (oldest, id));
        }
    }

    /// Notes from where on what came of chats still unread may have others missing between, before
    /// `messages` join those held.
    fn came_early(&mut self, messages: &[Message]) {
        for m in messages.iter().filter(|m| sent(m)) {
            if self.find(m.topic.as_deref(), &m.id).is_none() {
                self.early_from(key(m.topic.as_deref()), sort_key(m));
            }
        }
    }

    /// One of chat `k` joins those held at `at`: from there on in doubt, if the chat is unread.
    pub(super) fn early_from(&mut self, k: String, at: u64) {
        if unread(&self.state.topics, &k) {
            let early = self.state.early.entry(k).or_insert((at, false));
            early.0 = early.0.min(at);
        }
    }

    /// What came of chat `k` before its history was read may have others missing between: they
    /// are asked for.
    fn doubt(&mut self, k: &str) {
        let newest = self.list(k).iter().rfind(|m| sent(m));
        let newest = newest.map(|m| (sort_key(m), m.id.clone()));
        if let Some((at, id)) = newest
            && self.state.older.contains(k)
        {
            self.note_gap(k, at, id);
        }
        self.unsure(k);
        self.state.early.remove(k);
    }

    /// The gap of chat `k`, if it has one, may hold several, with messages between: the server,
    /// which knows what is held but not this, can't say where it ends.
    fn unsure(&mut self, k: &str) {
        if self.state.gaps.contains_key(k) {
            self.state.unsure.insert(k.to_owned());
        }
    }

    fn close_gap(&mut self, k: &str) {
        self.state.gaps.remove(k);
        self.state.unsure.remove(k);
        self.state.gap_ends.remove(k);
    }

    /// The message to ask before for what is missing of chat `k` after `boundary`.
    fn gap_end(&self, k: &str, boundary: u64) -> Option<String> {
        let end = self.state.gap_ends.get(k).map(|(_, id)| id.clone());
        end.or_else(|| self.frontier(k, boundary))
    }

    /// Which entries the owner's messages of chat `k` stand for, as a frame's `copies` says.
    fn note_copies(&mut self, k: &str, frame: &Value) {
        let copies = frame.get("copies").and_then(Value::as_object);
        if let Some((list, copies)) = self.state.messages.get_mut(k).zip(copies) {
            for message in list.iter_mut().filter(|m| m.from == Sender::Owner) {
                if let Some(entry) = copies.get(&message.id).and_then(Value::as_str)
                    && !message.copies.has(entry)
                {
                    message.copy_of = Some(entry.to_owned());
                    message.copies = Copies::default();
                    let same = message.same.clone().unwrap_or_default();
                    message.copies.add(&same, entry);
                }
            }
        }
    }

    /// Entry `id` of chat `k` shows by itself: no message of the owner's stands for it.
    fn free_entry(&mut self, k: &str, id: &str) {
        let list = self.state.messages.get_mut(k).into_iter().flatten();
        for message in list.filter(|m| m.from == Sender::Owner && m.copies.has(id)) {
            message.copy_of = None;
            message.copies = Copies::default();
        }
    }

    /// A chat's transcript history as the server read it, without what it knows is held here;
    /// what it says is missing before it is asked for.
    fn apply_history(&mut self, frame: &Value) -> Vec<Effect> {
        let is = |field: &str| frame.get(field) == Some(&Value::Bool(true));
        let mut messages = messages_of(frame.get("messages"));
        if let Some(first) = messages.first() {
            self.note_copies(&key(first.topic.as_deref()), frame);
        }
        let mut paged = false;
        if is("between")
            && let Some(first) = messages.first()
        {
            // The server holds others between these: what goes before what is held, or in a
            // gap, comes by pages, whole.
            let k = key(first.topic.as_deref());
            if self.state.older.contains(&k) {
                paged = true;
                // One on its way may be from before these.
                if self.state.fetching.contains(&k) {
                    self.state.refetch.insert(k.clone());
                }
                let start = self.frontier(&k, 0).and_then(|id| id.parse().ok());
                let gap = self.state.gaps.get(&k).copied();
                let end = gap.and_then(|gap| self.gap_end(&k, gap)?.parse::<u64>().ok());
                messages.retain(|m| {
                    let at = sort_key(m);
                    let missing = gap.zip(end).is_some_and(|(gap, end)| at > gap && at < end);
                    start.is_none_or(|start: u64| at > start) && !missing
                });
            }
        }
        let first = messages.iter().min_by_key(|m| sort_key(m));
        let Some(first) = first.filter(|_| is("catch_up")) else {
            self.came_early(&messages);
            self.upsert_all(messages);
            return vec![];
        };
        let (k, at, id) = (
            key(first.topic.as_deref()),
            sort_key(first),
            first.id.clone(),
        );
        // What it held as it connected may be from before its history was read.
        let doubted = self.state.early.get(&k).is_some_and(|(_, lost)| *lost);
        let held = !doubted && !self.settled_in(&messages).is_empty();
        self.upsert_all(messages);
        self.reach(&k, at, id.clone());
        if is("older") {
            self.state.older.insert(k.clone());
            if doubted || !is("joined") && !held {
                self.note_gap(&k, at, id);
            }
            if doubted {
                self.unsure(&k);
            }
        } else if !paged {
            self.state.older.remove(&k);
            self.close_gap(&k);
        }
        self.state.early.remove(&k);
        match self.state.gaps.get(&k) {
            Some(&boundary) => self.fill_gap(&k, boundary),
            None => vec![],
        }
    }

    /// A new connection: no page asked for on the last one comes, so those chats
    /// no longer load, which changes what they draw above their messages.
    pub(super) fn forget_requests(&mut self) {
        self.state.refetch.clear();
        for (_, lost) in self.state.early.values_mut() {
            *lost = true;
        }
        for k in std::mem::take(&mut self.state.fetching) {
            self.changes.chat(&k).reordered = true;
        }
    }

    /// Asks for the messages of a gap in chat `k` down to `boundary`.
    pub(super) fn fill_gap(&mut self, k: &str, boundary: u64) -> Vec<Effect> {
        // What this app draws from the log lacks nothing.
        if self.state.fetching.contains(k) || self.logged(Some(k)).is_some() {
            return vec![];
        }
        let Some(before) = self.gap_end(k, boundary) else {
            self.close_gap(k);
            return vec![];
        };
        self.state.fetching.insert(k.to_owned());
        self.changes.chat(k).reordered = true;
        vec![Effect::Older {
            topic: (k != ROOT).then(|| k.to_owned()),
            before,
        }]
    }

    /// An `older` page: its messages join the chat; a gap it has not reached
    /// the end of asks for the next.
    pub(super) fn apply_older(&mut self, frame: &Value) -> Vec<Effect> {
        let Ok(result) = wire::OlderResult::deserialize(frame) else {
            return vec![];
        };
        let k = key(result.topic.as_deref());
        self.note_copies(&k, frame);
        if self.state.refetch.remove(&k) {
            return vec![Effect::Older {
                topic: result.topic,
                before: result.before,
            }];
        }
        self.state.fetching.remove(&k);
        let messages: Vec<Message> = frame
            .get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .cloned()
            .filter_map(Message::from_json)
            .collect();
        let first = messages.iter().min_by_key(|m| sort_key(m));
        let first = first.map(|m| (sort_key(m), m.id.clone()));
        let oldest = first.as_ref().map(|(at, _)| *at);
        self.state.reached.remove(&k);
        // The flags change what the chat draws above its messages.
        self.changes.chat(&k).reordered = true;
        self.upsert_all(messages);
        if let Some((at, id)) = first.clone() {
            self.reach(&k, at, id);
        }
        if result.more {
            self.state.older.insert(k.clone());
        } else {
            self.state.older.remove(&k);
        }
        let Some(&boundary) = self.state.gaps.get(&k) else {
            return vec![];
        };
        // One asked for before the gap was there says nothing of it.
        let end = self.state.gap_ends.get(&k);
        if end.is_none_or(|(_, end)| *end == result.before) {
            // The server says where it meets what is held whole, as far as it can tell.
            let joined = frame.get("joined") == Some(&Value::Bool(true));
            let doubted = self.state.early.contains_key(&k) || self.state.unsure.contains(&k);
            let met = joined && !doubted;
            if !result.more || met || oldest.is_none_or(|oldest| oldest <= boundary) {
                self.close_gap(&k);
                return vec![];
            }
            self.state
                .gap_ends
                .extend(first.map(|first| (k.clone(), first)));
        }
        self.fill_gap(&k, boundary)
    }

    /// Asks for a chat's messages before the oldest it holds, as when the
    /// owner scrolled up to it: the `before` to send `older` with, when the
    /// server holds older ones and none are on their way. Holding none of
    /// the chat's messages, it asks with an empty `before` for the newest.
    pub fn load_older(&mut self, topic: Option<&str>) -> Option<String> {
        let k = key(topic);
        if !self.state.older.contains(&k) || self.state.fetching.contains(&k) {
            return None;
        }
        let before = self.frontier(&k, 0).unwrap_or_default();
        self.state.fetching.insert(k.clone());
        self.changes.chat(&k).reordered = true;
        Some(before)
    }

    /// Whether the server holds older messages of the chat than those held.
    pub fn has_older(&self, topic: Option<&str>) -> bool {
        self.state.older.contains(&key(topic))
    }

    /// Whether the chat's older messages are on their way.
    pub fn loading_older(&self, topic: Option<&str>) -> bool {
        self.state.fetching.contains(&key(topic))
    }

    /// The newest Progress of a chat: an older revision of the held plan changes nothing.
    fn apply_agent_progress(&mut self, event: wire::AgentProgress) {
        match event.progress {
            None => {
                if self.state.progress.remove(&event.topic).is_some() {
                    self.changes.progress = true;
                }
            }
            Some(progress) => {
                if let Some(held) = self.state.progress.get(&event.topic)
                    && held.id == progress.id
                    && progress.rev <= held.rev
                {
                    return;
                }
                self.state.progress.insert(event.topic, progress);
                self.changes.progress = true;
            }
        }
    }

    pub(super) fn apply_event(&mut self, frame: &Value, index: Option<usize>) -> Vec<Effect> {
        match frame.get("type").and_then(Value::as_str).unwrap_or("") {
            "queue" => {
                if let Ok(queue) = wire::Queue::deserialize(frame) {
                    if queue.items.is_empty() && queue.sending.is_none() && !queue.paused {
                        self.state.queues.remove(&queue.topic);
                    } else {
                        self.state.queues.insert(queue.topic.clone(), queue);
                    }
                    self.changes.queues = true;
                }
            }
            "agent_progress" => {
                // The event's own fields beside `type` and `seq`.
                if let Some(topic) = text(frame, "topic") {
                    let progress = frame
                        .get("progress")
                        .and_then(|p| wire::Progress::deserialize(p).ok());
                    self.apply_agent_progress(wire::AgentProgress { topic, progress });
                }
            }
            "group" => {
                if let Some(group) = frame
                    .get("group")
                    .and_then(|g| wire::Group::deserialize(g).ok())
                {
                    self.state.groups.insert(group.id.clone(), group);
                    self.changes.groups = true;
                }
            }
            // Merged into its project's group: its chats follow as `topic` events.
            "group_removed" => {
                if let Some(id) = text(frame, "id")
                    && self.state.groups.remove(&id).is_some()
                {
                    self.changes.groups = true;
                }
            }
            "topic" => {
                if let Some(wire) = frame
                    .get("topic")
                    .and_then(|t| wire::Topic::deserialize(t).ok())
                {
                    let mut topic = Topic::from_wire(wire);
                    self.carry(&mut topic);
                    self.changes.topics.insert(topic.id.clone());
                    let k = topic.id.clone();
                    let waited = |topic: &Topic| topic.history.is_some();
                    let read = !waited(&topic) && self.state.topics.get(&k).is_some_and(waited);
                    let held = topic
                        .fleet_key
                        .as_deref()
                        .and_then(|fleet_key| self.claim(fleet_key));
                    let is_logged = topic.log.is_some();
                    self.switches(&topic);
                    self.state.topics.insert(topic.id.clone(), topic);
                    // Drawn from its messages again: what was missing among them is wanted.
                    let unlogged = !is_logged && self.logged.remove(&k).is_some();
                    if let Some((held, unnamed)) = held {
                        self.joins(&k, unnamed);
                        self.upsert_all(retopic(held, &k).collect());
                    }
                    self.names_rows_from_here(&k);
                    if read && self.state.early.get(&k).is_some_and(|(_, lost)| *lost) {
                        self.doubt(&k);
                    } else if read {
                        self.state.early.remove(&k);
                    }
                    // Its history is read: what was missing here before can be had again.
                    if (read || unlogged)
                        && let Some(&boundary) = self.state.gaps.get(&k)
                    {
                        return self.fill_gap(&k, boundary);
                    }
                }
            }
            "project_files" => return vec![Effect::ProjectFiles(index)],
            "list" => {
                self.state.list = read_list(Some(frame));
                self.changes.list = true;
            }
            "pinned" => {
                self.state.pinned = Pinned::read(Some(frame));
                self.changes.pinned = true;
            }
            "topic_deleted" => {
                let Some(id) = text(frame, "topic") else {
                    return vec![];
                };
                let gone = self.state.topics.remove(&id);
                self.state.lines.remove(&id);
                self.logged.remove(&id);
                self.state.unswitched.remove(&id);
                self.changes.topics.insert(id.clone());
                if self.state.progress.remove(&id).is_some() {
                    self.changes.progress = true;
                }
                if let Some(mut held) = self.state.messages.remove(&id) {
                    self.changes.chat(&id).reordered = true;
                    held.retain(Message::is_unconfirmed);
                    self.set_aside(&id, gone.as_ref(), held);
                }
                if let Some(gone) = gone
                    && let Some(shared) = gone.shared
                {
                    let project = gone
                        .group
                        .as_ref()
                        .and_then(|g| self.state.groups.get(g))
                        .map_or(gone.title, |g| g.name.clone());
                    return vec![Effect::Unshared {
                        topic: id,
                        project,
                        by: shared.by,
                    }];
                }
            }
            "message" => {
                let Some(message) = frame.get("message").cloned().and_then(Message::from_json)
                else {
                    return vec![];
                };
                let previous = self.find(message.topic.as_deref(), &message.id).cloned();
                let (topic, id) = (message.topic.clone(), message.id.clone());
                let incoming = message.from == Sender::Agent
                    && previous.is_none()
                    && !message.is_hidden()
                    && !message.history;
                let alerted = brings_alert(&message, previous.as_ref());
                let mut effects = self.take(message);
                if incoming {
                    effects.push(Effect::Incoming {
                        topic: topic.clone(),
                        id: id.clone(),
                    });
                }
                if alerted {
                    effects.push(Effect::Alerted { topic, id });
                }
                return effects;
            }
            "messages" => {
                // A revived conversation's transcript, all at once; never incoming.
                return self.apply_history(frame);
            }
            "progress" => return self.apply_progress(frame),
            "edit" => {
                let Some(message) = frame.get("message").cloned().and_then(Message::from_json)
                else {
                    return vec![];
                };
                let previous = self.find(message.topic.as_deref(), &message.id).cloned();
                let alerted = brings_alert(&message, previous.as_ref());
                let (topic, id) = (message.topic.clone(), message.id.clone());
                if message.history {
                    self.free_entry(&key(topic.as_deref()), &id);
                }
                let mut effects = self.take(message);
                if alerted {
                    effects.push(Effect::Alerted { topic, id });
                }
                return effects;
            }
            "receipt" => {
                if let Ok(told) = wire::MessageReceipt::deserialize(frame) {
                    self.update(told.topic.as_deref(), &told.id, |m| {
                        let waited = waits(m);
                        m.receipt = told.receipt;
                        m.cancellable = told.cancellable;
                        if waited || waits(m) {
                            waits_for(m, told.reason);
                        }
                        m.let_go();
                    });
                }
            }
            "buttons_cleared" => {
                // How it can still be answered, or why not, when it says.
                let answerable: Option<wire::Answerable> = frame
                    .get("answerable")
                    .cloned()
                    .and_then(|value| serde_json::from_value(value).ok());
                // A question menu that loses its buttons takes no more answers.
                if let Some(id) = id(frame, "id") {
                    self.update(text(frame, "topic").as_deref(), &id, |m| {
                        m.buttons.clear();
                        // Nobody follows an owner's message that waited: it waits no longer.
                        settle(m, None);
                        if let Some(question) = m.question.as_mut() {
                            question.resolved = true;
                            if answerable.is_some() {
                                question.answerable.clone_from(&answerable);
                            }
                        }
                        // As does a permission dialog: it closed.
                        if let Some(approval) = m.approval.as_mut() {
                            approval
                                .decision
                                .get_or_insert(wire::ApprovalDecision::Closed);
                            if answerable.is_some() {
                                approval.answerable.clone_from(&answerable);
                            }
                        }
                        // And a secret request's card: it ended.
                        close_secret(m);
                    });
                }
            }
            "outcome" => {
                let outcome = text(frame, "outcome");
                let Some(outcome) = outcome.as_deref().and_then(outcome_of) else {
                    return vec![];
                };
                if let Some(id) = id(frame, "id") {
                    // A refusal comes twice: first alone, then with why. Each outcome replaces the reason.
                    let reason = (outcome == Delivery::Rejected)
                        .then(|| text(frame, "reason").filter(|r| !r.is_empty()))
                        .flatten();
                    self.update(text(frame, "topic").as_deref(), &id, |m| {
                        m.delivery = Some(outcome);
                        m.reason = reason;
                        m.let_go();
                    });
                }
            }
            "delivered" => {
                if let Some(id) = id(frame, "id") {
                    for (k, list) in self.state.messages.iter_mut() {
                        let Some(m) = list.iter_mut().find(|m| m.id == id) else {
                            continue;
                        };
                        if matches!(m.delivery, Some(Delivery::Queued | Delivery::Sending)) {
                            m.delivery = Some(Delivery::Delivered);
                            self.changes
                                .messages
                                .entry(k.clone())
                                .or_default()
                                .updated
                                .insert(id.clone());
                        }
                    }
                }
            }
            "chat_line" => {
                if let Ok(line) = wire::ChatLine::deserialize(frame) {
                    self.changes.topics.insert(line.topic.clone());
                    self.state.lines.insert(line.topic.clone(), line);
                }
            }
            "read" => {
                if let (Some(topic), Some(n)) = (text(frame, "topic"), frame["n"].as_u64())
                    && let Some(line) = self.state.lines.get_mut(&topic)
                    && text(frame, "log_chat").as_ref() == Some(&line.log_chat)
                {
                    line.read_n = line.read_n.max(n);
                    self.changes.topics.insert(topic);
                }
                if let Some(upto) = id(frame, "upto").and_then(|u| u.parse().ok()) {
                    self.mark_read(text(frame, "topic").as_deref(), upto);
                }
            }
            _ => {}
        }
        vec![]
    }

    /// A `progress` event: applied to the held copy at its `base`; ignored when
    /// the copy is already at its `rev` or past it; otherwise the message's copy
    /// is asked for once, with this and later events for it held until it arrives.
    fn apply_progress(&mut self, frame: &Value) -> Vec<Effect> {
        let Ok(delta) = wire::ProgressDelta::deserialize(frame) else {
            return vec![];
        };
        let waiting = awaiting_key(delta.topic.as_deref(), &delta.id);
        if let Some(held) = self.state.awaiting.get_mut(&waiting) {
            held.push(frame.clone());
            return vec![];
        }
        if let Some(held) = self.find(delta.topic.as_deref(), &delta.id) {
            if let Some(next) = applied(&delta, held) {
                self.upsert_all(vec![next]);
                return vec![];
            }
            // Already at this revision or past it: nothing to change or ask.
            if held.rev >= delta.rev {
                return vec![];
            }
        }
        self.state.awaiting.insert(waiting, vec![frame.clone()]);
        vec![Effect::GetMessage {
            topic: delta.topic,
            id: delta.id,
        }]
    }

    /// The answer to `get_message`: the message as it is now replaces a copy
    /// not newer than it; held events that follow on from it apply in order.
    pub(super) fn apply_copy(&mut self, frame: &Value) -> Vec<Effect> {
        let Some(id) = text(frame, "id") else {
            return vec![];
        };
        let topic = text(frame, "topic");
        let held = self
            .state
            .awaiting
            .remove(&awaiting_key(topic.as_deref(), &id))
            .unwrap_or_default();
        let message = frame
            .get("message")
            .filter(|m| !m.is_null())
            .cloned()
            .and_then(Message::from_json);
        let mut effects = vec![];
        if let Some(message) = message {
            let current = self.find(topic.as_deref(), &id).map_or(0, |m| m.rev);
            // A copy older than the one held, as after a newer full edit, leaves it.
            if message.rev >= current {
                effects = self.take(message);
            }
        }
        for event in held {
            let Ok(delta) = wire::ProgressDelta::deserialize(&event) else {
                continue;
            };
            if let Some(next) = self
                .find(topic.as_deref(), &id)
                .and_then(|current| applied(&delta, current))
            {
                self.upsert_all(vec![next]);
            }
        }
        effects
    }
}

/// Whether the server has yet to read chat `k`'s history.
fn unread(topics: &BTreeMap<String, Topic>, k: &str) -> bool {
    topics.get(k).is_some_and(|topic| topic.history.is_some())
}

/// What an `outcome` on the wire says.
pub(super) fn outcome_of(outcome: &str) -> Option<Delivery> {
    match outcome {
        "accepted" => Some(Delivery::Accepted),
        "rejected" => Some(Delivery::Rejected),
        _ => None,
    }
}

/// The owner's message waits for its agent.
fn waits(message: &Message) -> bool {
    message.from == Sender::Owner && message.receipt == Some(wire::Receipt::Waiting)
}

/// Sets what a waiting owner's message waits for; why one was refused stays.
fn waits_for(message: &mut Message, reason: Option<String>) {
    if message.delivery != Some(Delivery::Rejected) {
        message.reason = reason;
    }
}

/// Sets whether an owner's message waits, with Cancel and for what (`listed`): one that
/// doesn't loses a waiting receipt alone. True when that changed it.
fn settle(message: &mut Message, listed: Option<&wire::MessageReceipt>) -> bool {
    // One that waits here is not the server's to say.
    if message.is_held() {
        return false;
    }
    let before = (message.receipt, message.cancellable, message.reason.clone());
    match listed {
        Some(listed) => {
            message.receipt = Some(wire::Receipt::Waiting);
            waits_for(message, listed.reason.clone());
        }
        None if waits(message) => {
            message.receipt = None;
            waits_for(message, None);
        }
        None => {}
    }
    message.cancellable = listed.is_some_and(|listed| listed.cancellable);
    before != (message.receipt, message.cancellable, message.reason.clone())
}
