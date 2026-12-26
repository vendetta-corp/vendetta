//! Snapshot, backfill gap, and live event application for [`super::Chat`].

use super::Chat;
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

impl Chat {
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
            topic.read = topic
                .read
                .max(self.state.topics.get(&topic.id).map_or(0, |t| t.read));
            topics.insert(topic.id.clone(), topic);
        }
        self.changes
            .topics
            .extend(self.state.topics.keys().cloned());
        self.changes.topics.extend(topics.keys().cloned());
        // Topics missing from a snapshot were deleted on the server, but for one
        // this endpoint names by another id, after a switch between a coordinator
        // and its worker (`fleet_key`): its messages move to that chat, since the
        // `known` the hello listed kept them out of this snapshot. One this endpoint
        // names by no key yet (a just-started coordinator learns a chat's key after
        // its snapshot) keeps them until a `topic` names that key.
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
        for k in gone {
            let to = self
                .state
                .topics
                .get(&k)
                .and_then(|t| t.fleet_key.as_deref())
                .and_then(|fleet_key| by_fleet_key.get(fleet_key))
                .map(|to| (*to).to_owned());
            let held = self.state.messages.remove(&k).unwrap_or_default();
            if let Some(to) = to {
                moved.extend(retopic(held, &to));
            } else if let Some(fleet_key) =
                self.state.topics.get(&k).and_then(|t| t.fleet_key.clone())
                && !held.is_empty()
            {
                self.state
                    .unclaimed
                    .entry(fleet_key)
                    .or_default()
                    .extend(held);
            }
            self.changes.chat(&k).reordered = true;
        }
        for (fleet_key, to) in &by_fleet_key {
            if let Some(held) = self.state.unclaimed.remove(*fleet_key) {
                moved.extend(retopic(held, to));
            }
        }
        self.state.topics = topics;
        self.upsert_all(moved);
        let root_read = text(frame, "root_read")
            .and_then(|r| r.parse().ok())
            .unwrap_or(0);
        self.state.root_read = self.state.root_read.max(root_read);
        let messages = messages_of(frame.get("messages"));
        // A chat whose snapshot starts after the newest message held here has
        // a gap the server can fill: what came between.
        let older: BTreeSet<String> = each::<String>(frame.get("older")).into_iter().collect();
        // Where what is held here reaches into what the server holds, nothing is missing.
        let joined: BTreeSet<String> = each::<String>(frame.get("joined")).into_iter().collect();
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
        // Nor where the oldest it carries is held here already.
        let held = |(k, _, id): &&(String, u64, String)| self.find(Some(k), id).is_some();
        let held: BTreeSet<String> = oldest.iter().filter(held).map(|o| o.0.clone()).collect();
        // Chats the server holds nothing more of have no gap left to fill; of one whose
        // history it has yet to read, it can't say.
        let topics = &self.state.topics;
        let unread = |k: &String| topics.get(k).is_some_and(|topic| topic.history.is_some());
        self.state
            .gaps
            .retain(|k, _| older.contains(k) || unread(k));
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
        }));
        // Read whole, revisions included.
        self.upsert_all(messages);
        for (k, at, id) in oldest {
            self.reach(&k, at, id.clone());
            if !joined.contains(&k) && !held.contains(&k) && !self.shows_live(&k, &id) {
                self.note_gap(&k, at);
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
        let still: HashMap<(&str, &str), bool> = listed
            .iter()
            .map(|w| {
                (
                    (w.topic.as_deref().unwrap_or(ROOT), w.id.as_str()),
                    w.cancellable,
                )
            })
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
            settle(m, None);
        }
    }

    /// The oldest message of chat `k` read so far after `boundary`, to ask before.
    fn frontier(&self, k: &str, boundary: u64) -> Option<String> {
        let held = self.state.messages.get(k).into_iter().flatten();
        held.filter(|m| sent(m))
            .map(|m| (sort_key(m), &m.id))
            .chain(self.state.reached.get(k).map(|(at, id)| (*at, id)))
            .filter(|(at, _)| *at > boundary)
            .min()
            .map(|(_, id)| id.clone())
    }

    /// Notes how far back what the server brought of chat `k` goes, to its message `id`, when the
    /// chat doesn't hold that one, so what came before it can still be asked for.
    fn reach(&mut self, k: &str, at: u64, id: String) {
        if !self.list(k).iter().any(|m| m.id == id) {
            self.state.reached.insert(k.to_owned(), (at, id));
        }
    }

    /// Whether a live message of chat `k` shows the transcript's entry `id`.
    fn shows_live(&self, k: &str, id: &str) -> bool {
        self.list(k).iter().any(|m| m.copies.has(id))
    }

    /// The server brings chat `k`'s messages from `oldest` on, and it goes on before them: what
    /// came between those and the ones held here is missing.
    fn note_gap(&mut self, k: &str, oldest: u64) {
        let held = self.state.messages.get(k).into_iter().flatten();
        let before = held.filter(|m| sent(m)).map(sort_key);
        if let Some(held) = before.filter(|at| *at < oldest).max() {
            let boundary = self.state.gaps.get(k).map_or(held, |&at| at.min(held));
            self.state.gaps.insert(k.to_owned(), boundary);
        }
    }

    /// A chat's transcript history as the server read it, without what it knows is held here;
    /// what it says is missing before it is asked for.
    fn apply_history(&mut self, frame: &Value) -> Vec<Effect> {
        let is = |field: &str| frame.get(field) == Some(&Value::Bool(true));
        let messages = messages_of(frame.get("messages"));
        let first = messages.iter().min_by_key(|m| sort_key(m));
        let Some(first) = first.filter(|_| is("catch_up")) else {
            self.upsert_all(messages);
            return vec![];
        };
        let (k, at, id) = (
            key(first.topic.as_deref()),
            sort_key(first),
            first.id.clone(),
        );
        let held = self.find(Some(&k), &id).is_some();
        self.upsert_all(messages);
        self.reach(&k, at, id.clone());
        if !is("older") {
            self.state.gaps.remove(&k);
        } else {
            self.state.older.insert(k.clone());
            // One that begins with what is held here misses nothing before it.
            if !is("joined") && !held && !self.shows_live(&k, &id) {
                self.note_gap(&k, at);
            }
        }
        match self.state.gaps.get(&k) {
            Some(&boundary) => self.fill_gap(&k, boundary),
            None => vec![],
        }
    }

    /// A new connection: no page asked for on the last one comes, so those chats
    /// no longer load, which changes what they draw above their messages.
    pub(super) fn forget_requests(&mut self) {
        for k in std::mem::take(&mut self.state.fetching) {
            self.changes.chat(&k).reordered = true;
        }
    }

    /// Asks for the messages of a gap in chat `k` down to `boundary`.
    pub(super) fn fill_gap(&mut self, k: &str, boundary: u64) -> Vec<Effect> {
        if self.state.fetching.contains(k) {
            return vec![];
        }
        let Some(before) = self.frontier(k, boundary) else {
            self.state.gaps.remove(k);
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
        if let Some((at, id)) = first {
            self.reach(&k, at, id);
        }
        if !result.more {
            self.state.older.remove(&k);
            self.state.gaps.remove(&k);
            return vec![];
        }
        self.state.older.insert(k.clone());
        let Some(&boundary) = self.state.gaps.get(&k) else {
            return vec![];
        };
        if oldest.is_none_or(|oldest| oldest <= boundary) {
            self.state.gaps.remove(&k);
            return vec![];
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
                    topic.read = topic
                        .read
                        .max(self.state.topics.get(&topic.id).map_or(0, |t| t.read));
                    self.changes.topics.insert(topic.id.clone());
                    let k = topic.id.clone();
                    let waited = |topic: &Topic| topic.history.is_some();
                    let read = !waited(&topic) && self.state.topics.get(&k).is_some_and(waited);
                    let held = topic
                        .fleet_key
                        .as_deref()
                        .and_then(|fleet_key| self.state.unclaimed.remove(fleet_key))
                        .map(|held| retopic(held, &topic.id).collect::<Vec<_>>());
                    self.state.topics.insert(topic.id.clone(), topic);
                    if let Some(held) = held {
                        self.upsert_all(held);
                    }
                    // Its history is read: what was missing here before can be had again.
                    if read && let Some(&boundary) = self.state.gaps.get(&k) {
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
                self.changes.topics.insert(id.clone());
                if self.state.progress.remove(&id).is_some() {
                    self.changes.progress = true;
                }
                if self.state.messages.remove(&id).is_some() {
                    self.changes.chat(&id).reordered = true;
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
                self.upsert_all(vec![message]);
                let mut effects = vec![];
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
                self.upsert_all(vec![message]);
                if alerted {
                    return vec![Effect::Alerted { topic, id }];
                }
            }
            "receipt" => {
                if let Ok(told) = wire::MessageReceipt::deserialize(frame) {
                    self.update(told.topic.as_deref(), &told.id, |m| {
                        m.receipt = told.receipt;
                        m.cancellable = told.cancellable;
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
                        if let Some(secret) = m.secret.as_mut() {
                            secret.decision.get_or_insert(wire::SecretDecision {
                                state: wire::SecretState::Closed,
                                scope: None,
                                vault: None,
                            });
                        }
                    });
                }
            }
            "outcome" => {
                let outcome = match frame.get("outcome").and_then(Value::as_str) {
                    Some("accepted") => Delivery::Accepted,
                    Some("rejected") => Delivery::Rejected,
                    _ => return vec![],
                };
                if let Some(id) = id(frame, "id") {
                    // A refusal comes twice: first alone, then with why. Each outcome replaces the reason.
                    let reason = (outcome == Delivery::Rejected)
                        .then(|| text(frame, "reason").filter(|r| !r.is_empty()))
                        .flatten();
                    self.update(text(frame, "topic").as_deref(), &id, |m| {
                        m.delivery = Some(outcome);
                        m.reason = reason;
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
            "read" => {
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
    pub(super) fn apply_copy(&mut self, frame: &Value) {
        let Some(id) = text(frame, "id") else {
            return;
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
        if let Some(message) = message {
            let current = self.find(topic.as_deref(), &id).map_or(0, |m| m.rev);
            // A copy older than the one held, as after a newer full edit, leaves it.
            if message.rev >= current {
                self.upsert_all(vec![message]);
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
    }
}

/// The owner's message waits for its agent.
fn waits(message: &Message) -> bool {
    message.from == Sender::Owner && message.receipt == Some(wire::Receipt::Waiting)
}

/// Sets whether an owner's message waits, and with Cancel (`waits`): one that
/// doesn't loses a waiting receipt alone. True when that changed it.
fn settle(message: &mut Message, waits: Option<bool>) -> bool {
    let waiting = Some(wire::Receipt::Waiting);
    let receipt = match waits {
        Some(_) => waiting,
        None if message.receipt == waiting => None,
        None => message.receipt,
    };
    let next = (receipt, waits.unwrap_or(false));
    if (message.receipt, message.cancellable) == next {
        return false;
    }
    (message.receipt, message.cancellable) = next;
    true
}
