//! The chat state an app keeps of the server, as the iOS kit kept it: chats,
//! their messages merged into local history, queues, and read markers, built
//! from the app protocol's frames. Each app owns one engine; every call says
//! what it changed (`Report`), so an app updates only those chats and messages
//! in its own copy. Frames that carry no chat state (results, blobs, tasks,
//! people) pass through for the app to read itself.
use crate::models::{AgentState, Delivery, Message, Sender, Topic};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use vendetta_app_wire as wire;

pub const ROOT: &str = "";
pub const MAX_MESSAGES: usize = 1500;
/// What a send says when nothing confirmed it: the connection that carried
/// it dropped, or the app ended, before Vendetta said whether it took it.
pub const UNCONFIRMED: &str = "Not confirmed";
/// The saved state's format; a state saved in another one starts over from the server.
pub const FORMAT: u32 = 3;
/// The most content keys a `hello` lists as `known`.
pub const KNOWN_KEYS: usize = 8000;

pub fn key(topic: Option<&str>) -> String {
    topic.unwrap_or(ROOT).to_owned()
}

/// What the server offers this device.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Features {
    pub personal_hub: bool,
    pub narration: bool,
    pub narration_rewrite: bool,
    pub transcription: bool,
    /// The most voice one send carries; none until the server said.
    pub voice_max_seconds: Option<u32>,
    pub web_push_key: Option<String>,
    pub admin: bool,
}

impl Features {
    fn apply(&mut self, features: wire::Features) {
        self.personal_hub = features.personal_hub;
        self.narration = features.narration;
        self.narration_rewrite = features.narration_rewrite;
        self.transcription = features.transcription;
        if features.voice_max_seconds > 0 {
            self.voice_max_seconds = Some(features.voice_max_seconds);
        }
        self.web_push_key = features.web_push_key;
        self.admin = features.admin;
    }
}

/// Everything held.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub format: u32,
    pub epoch: String,
    pub seq: u64,
    pub root_read: u64,
    pub device: Option<String>,
    pub features: Features,
    pub groups: BTreeMap<String, wire::Group>,
    pub topics: BTreeMap<String, Topic>,
    #[serde(skip)]
    pub messages: BTreeMap<String, Vec<Message>>,
    pub queues: BTreeMap<String, wire::Queue>,
    /// Queued messages a server restart dropped before they were sent.
    pub dropped: BTreeMap<String, Vec<wire::QueueItem>>,
    /// Each chat's Progress, by topic, while its agent has a plan.
    #[serde(default)]
    pub progress: BTreeMap<String, wire::Progress>,
    /// `progress` events held while their message's copy is asked for.
    #[serde(skip)]
    pub awaiting: HashMap<String, Vec<Value>>,
    /// Chats, by key, whose older messages the server holds past those held
    /// here, as the last snapshot or `older_result` said.
    #[serde(default)]
    pub older: BTreeSet<String>,
    /// Chats with an `older` request on its way on this connection.
    #[serde(skip)]
    pub fetching: BTreeSet<String>,
    /// Chats a snapshot left a gap in, by the order of the newest message held
    /// before it: `older` pages fill it down to there.
    #[serde(default)]
    pub gaps: BTreeMap<String, u64>,
    /// Messages of chats a snapshot left out, by `fleet_key`, while this endpoint
    /// names no chat by that key: the first chat it names by it takes them.
    #[serde(skip)]
    pub unclaimed: HashMap<String, Vec<Message>>,
}

/// What one chat's list did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatChange {
    /// Messages were removed, reordered, or trimmed, or the chat is gone: the
    /// app takes its whole order again.
    pub reordered: bool,
    /// Messages added at the end, in order.
    pub appended: Vec<String>,
    /// Messages changed in place.
    pub updated: BTreeSet<String>,
}

/// How one chat's change reaches an app's copy.
pub enum ChatReport<'a> {
    /// The chat holds no messages any more.
    Gone,
    /// Take the whole order again, with these new or changed messages.
    Reordered {
        order: &'a [Message],
        changed: Vec<&'a Message>,
    },
    /// Replace these at their indexes, then add these at the end.
    InPlace {
        updated: Vec<(usize, &'a Message)>,
        appended: &'a [Message],
    },
}

impl ChatChange {
    /// What the app does with this change to chat `k` of `state`.
    pub fn report<'a>(&self, state: &'a State, k: &str) -> ChatReport<'a> {
        let Some(list) = state.messages.get(k) else {
            return ChatReport::Gone;
        };
        if self.reordered {
            // Messages appended before a later step reordered the chat are new to the app too.
            let changed = list
                .iter()
                .filter(|m| self.updated.contains(&m.id) || self.appended.contains(&m.id))
                .collect();
            return ChatReport::Reordered {
                order: list,
                changed,
            };
        }
        let start = list.len() - self.appended.len().min(list.len());
        let updated = list[..start]
            .iter()
            .enumerate()
            .filter(|(_, m)| self.updated.contains(&m.id))
            .collect();
        ChatReport::InPlace {
            updated,
            appended: &list[start..],
        }
    }
}

/// What a call changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub topics: BTreeSet<String>,
    pub groups: bool,
    pub queues: bool,
    pub dropped: bool,
    pub progress: bool,
    pub messages: BTreeMap<String, ChatChange>,
}

impl Changes {
    fn chat(&mut self, k: &str) -> &mut ChatChange {
        self.messages.entry(k.to_owned()).or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.topics.is_empty()
            && !self.groups
            && !self.queues
            && !self.dropped
            && !self.progress
            && self.messages.is_empty()
    }
}

/// What a frame asks of the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// A frame or event that carries no chat state, for the app to read
    /// itself: the event's index in an `events` batch, else the frame.
    Pass(Option<usize>),
    Paired {
        device: String,
        token: String,
    },
    /// A connection came online, with a `welcome` or a `snapshot`.
    Connected,
    /// A `snapshot` replaced the state held.
    Resynced,
    Sent {
        client_id: String,
        id: String,
    },
    SendFailed {
        client_id: String,
        message: String,
        /// The refusal's code, as the frame named it: `starting` says to
        /// queue the message instead.
        reason: Option<String>,
    },
    /// A new agent message, live.
    Incoming {
        topic: Option<String>,
        id: String,
    },
    /// A live message or edit first brought an agent's alert.
    Alerted {
        topic: Option<String>,
        id: String,
    },
    /// A `progress` event did not apply: ask for the message with `get_message`.
    GetMessage {
        topic: Option<String>,
        id: String,
    },
    /// Ask for the chat's messages before `before` with `older`: a snapshot
    /// left a gap the server can fill.
    Older {
        topic: Option<String>,
        before: String,
    },
    /// A chat another person shared is gone here.
    Unshared {
        topic: String,
        project: String,
        by: String,
    },
    /// The project files, pushed whole: the event's index, as `Pass`.
    ProjectFiles(Option<usize>),
}

fn text(frame: &Value, field: &str) -> Option<String> {
    frame.get(field)?.as_str().map(str::to_owned)
}

fn seq_of(frame: &Value) -> Option<u64> {
    frame.get("seq")?.as_f64().map(|n| n as u64)
}

/// A decimal ID the server may send as a string or a number.
fn id(frame: &Value, field: &str) -> Option<String> {
    match frame.get(field)? {
        Value::String(value) => Some(value.clone()),
        Value::Number(value) => value
            .as_f64()
            .filter(|n| n.is_finite())
            .map(|n| (n as i64).to_string()),
        _ => None,
    }
}

/// Each element read on its own, so one the app cannot read leaves the rest.
fn each<T: serde::de::DeserializeOwned>(value: Option<&Value>) -> Vec<T> {
    value
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(|v| T::deserialize(v).ok()).collect())
        .unwrap_or_default()
}

fn messages_of(value: Option<&Value>) -> Vec<Message> {
    value
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .cloned()
                .filter_map(Message::from_json)
                .collect()
        })
        .unwrap_or_default()
}

fn has_null(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.values().any(|v| v.is_null() || has_null(v)),
        Value::Array(list) => list.iter().any(has_null),
        _ => false,
    }
}

fn strip_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(strip_nulls);
        }
        Value::Array(list) => list.iter_mut().for_each(strip_nulls),
        _ => {}
    }
}

fn awaiting_key(topic: Option<&str>, id: &str) -> String {
    format!("{}\n{id}", key(topic))
}

/// A message the server sent, not a local placeholder.
fn sent(message: &Message) -> bool {
    message.numeric_id() > 0
}

fn sort_key(message: &Message) -> u64 {
    match message.numeric_id() {
        0 => (message.ts.max(0) as u64)
            .saturating_mul(1000)
            .saturating_add(999),
        n => n,
    }
}

fn rank(delivery: Option<Delivery>) -> u8 {
    match delivery {
        None => 0,
        Some(Delivery::Sending) => 1,
        Some(Delivery::Queued) => 2,
        Some(Delivery::Delivered) => 3,
        Some(Delivery::Failed) => 4,
        Some(Delivery::Accepted | Delivery::Rejected) => 5,
    }
}

fn later(left: Option<Delivery>, right: Option<Delivery>) -> Option<Delivery> {
    if rank(left) >= rank(right) {
        left
    } else {
        right
    }
}

/// An owner message's delivery as a new copy of it arrives. The server's own
/// copy means the server has it, whatever this device last feared.
fn delivery(previous: &Message, incoming: &Message) -> Option<Delivery> {
    if previous.delivery == Some(Delivery::Failed) && !incoming.id.starts_with("local-") {
        return incoming.delivery;
    }
    later(previous.delivery, incoming.delivery)
}

/// Why a refused owner message was refused, as a new copy of it arrives.
fn reason(previous: &Message, incoming: &Message) -> Option<String> {
    if incoming.delivery != Some(Delivery::Rejected) {
        return None;
    }
    incoming.reason.clone().or_else(|| previous.reason.clone())
}

fn same_content(a: &Message, b: &Message) -> bool {
    let other = b.same.as_deref().unwrap_or_default();
    a.same.iter().flatten().any(|key| other.contains(key))
}

/// A live agent message with an alert its earlier copy lacked.
fn brings_alert(message: &Message, previous: Option<&Message>) -> bool {
    message.from == Sender::Agent
        && message.alert.is_some()
        && !message.history
        && previous.is_none_or(|p| p.alert.is_none())
}

/// The message a progress change makes of `held`, when `held` is at its
/// base, is a running turn, and has the responses it keeps.
fn applied(delta: &wire::ProgressDelta, held: &Message) -> Option<Message> {
    let responses = held.responses.as_deref().unwrap_or_default();
    let from = delta.from as usize;
    if held.rev != delta.base || held.format != wire::TextFormat::Progress || from > responses.len()
    {
        return None;
    }
    let mut next = held.clone();
    next.responses = Some(
        responses[..from]
            .iter()
            .chain(&delta.responses)
            .cloned()
            .collect(),
    );
    let same = held.same.as_deref().unwrap_or_default();
    next.same = Some(same.iter().take(from).chain(&delta.same).cloned().collect());
    next.thinking = (!delta.thinking.is_empty()).then(|| delta.thinking.clone());
    next.links = (!delta.links.is_empty()).then(|| delta.links.clone());
    next.refs = (!delta.refs.is_empty()).then(|| delta.refs.clone());
    next.rev = delta.rev;
    next.edited = Some(delta.edited);
    Some(next)
}

/// The engine: the state held, and what changed since the last report.
#[derive(Default)]
pub struct Chat {
    pub state: State,
    changes: Changes,
}

impl Chat {
    pub fn new() -> Chat {
        Chat::default()
    }

    /// What changed since the last call, taken.
    pub fn take_changes(&mut self) -> Changes {
        std::mem::take(&mut self.changes)
    }

    // MARK: Frames

    /// Applies one frame as the server sent it. A null field is read as an
    /// absent one, as the apps' decoders read it.
    pub fn apply(&mut self, frame: &Value) -> Vec<Effect> {
        if has_null(frame) {
            let mut frame = frame.clone();
            strip_nulls(&mut frame);
            return self.apply_frame(&frame);
        }
        self.apply_frame(frame)
    }

    fn apply_frame(&mut self, frame: &Value) -> Vec<Effect> {
        if frame.get("type").and_then(Value::as_str) == Some("events") {
            // Several events at once, such as the missed ones after a reconnect.
            let mut effects = Vec::new();
            for (index, event) in frame
                .get("events")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .enumerate()
            {
                effects.extend(self.apply_one(event, Some(index)));
            }
            if let Some(seq) = seq_of(frame) {
                self.state.seq = self.state.seq.max(seq);
            }
            return effects;
        }
        self.apply_one(frame, None)
    }

    /// Whether a pushed frame is new: one without a sequence number always is.
    fn newer(&mut self, frame: &Value) -> bool {
        if let Some(seq) = seq_of(frame) {
            if seq <= self.state.seq {
                return false;
            }
            self.state.seq = seq;
        }
        true
    }

    fn apply_one(&mut self, frame: &Value, index: Option<usize>) -> Vec<Effect> {
        let pass = vec![Effect::Pass(index)];
        match frame.get("type").and_then(Value::as_str).unwrap_or("") {
            "paired" => {
                let (Some(device), Some(token)) = (text(frame, "device"), text(frame, "token"))
                else {
                    return vec![];
                };
                self.state.device = Some(device.clone());
                vec![Effect::Paired { device, token }]
            }
            "snapshot" => {
                // A new connection: copies asked for on the last one never come.
                self.state.awaiting.clear();
                self.state.fetching.clear();
                let mut effects = vec![Effect::Connected, Effect::Resynced];
                effects.extend(self.apply_snapshot(frame));
                effects
            }
            "older_result" => self.apply_older(frame),
            "message_copy" => {
                self.apply_copy(frame);
                vec![]
            }
            "welcome" => {
                self.state.awaiting.clear();
                self.state.fetching.clear();
                if let Ok(welcome) = wire::Welcome::deserialize(frame) {
                    self.state.epoch = welcome.epoch;
                    self.state.device = Some(welcome.device);
                    self.state.features.apply(welcome.features);
                }
                let mut effects = vec![Effect::Connected];
                // A gap the last connection was filling goes on from where it got.
                let gaps: Vec<(String, u64)> = self
                    .state
                    .gaps
                    .iter()
                    .map(|(k, o)| (k.clone(), *o))
                    .collect();
                for (k, boundary) in gaps {
                    effects.extend(self.fill_gap(&k, boundary));
                }
                effects
            }
            "sent" => {
                let (Some(client_id), Some(id)) = (text(frame, "client_id"), id(frame, "id"))
                else {
                    return vec![];
                };
                self.confirm_sent(&client_id, &id);
                vec![Effect::Sent { client_id, id }]
            }
            "send_failed" => {
                let Some(client_id) = text(frame, "client_id") else {
                    return vec![];
                };
                let message = text(frame, "message").unwrap_or_else(|| "Not sent".to_owned());
                let refusal = frame
                    .get("reason")
                    .and_then(|r| wire::Refusal::deserialize(r).ok());
                self.update_local(&client_id, |m| {
                    m.delivery = Some(Delivery::Failed);
                    m.error = Some(message.clone());
                    m.refusal = refusal;
                });
                let reason = text(frame, "reason").filter(|reason| !reason.is_empty());
                vec![Effect::SendFailed {
                    client_id,
                    message,
                    reason,
                }]
            }
            "features" => {
                if self.newer(frame)
                    && let Some(features) = frame
                        .get("features")
                        .and_then(|f| wire::Features::deserialize(f).ok())
                {
                    self.state.features.apply(features);
                }
                vec![]
            }
            "tasks" | "jobs" | "shares" | "people" | "people_overview" | "sandboxes"
            | "projects" | "workers" => {
                // Pushed whole, so a replayed one only repeats what is held.
                if self.newer(frame) { pass } else { vec![] }
            }
            "error"
            | "toast"
            | "blob"
            | "narration_part"
            | "narration_result"
            | "queue_result"
            | "timer_result"
            | "page_result"
            | "schedule_result"
            | "task_result"
            | "agents_result"
            | "people_result"
            | "sharing_result"
            | "projects_result"
            | "hosts_result"
            | "shares_result"
            | "notes_result"
            | "jobs_result"
            | "workers_result"
            | "media_result"
            | "transcribe_result"
            | "push_registered"
            | "web_push_registered"
            | "web_push_unregistered" => pass,
            "pong" => vec![],
            _ => {
                let Some(seq) = seq_of(frame) else {
                    return vec![];
                };
                if seq <= self.state.seq {
                    return vec![];
                }
                self.state.seq = seq;
                self.apply_event(frame, index)
            }
        }
    }

    fn apply_snapshot(&mut self, frame: &Value) -> Vec<Effect> {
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
        for k in &older {
            let newest_held = self
                .state
                .messages
                .get(k)
                .and_then(|list| list.iter().filter(|m| sent(m)).map(sort_key).max());
            let oldest_sent = messages
                .iter()
                .filter(|m| key(m.topic.as_deref()) == *k)
                .map(sort_key)
                .min();
            if let (Some(held), Some(sent)) = (newest_held, oldest_sent)
                && held < sent
            {
                let boundary = self.state.gaps.get(k).map_or(held, |&o| o.min(held));
                self.state.gaps.insert(k.clone(), boundary);
            }
        }
        // Chats the server holds nothing more of have no gap left to fill.
        self.state.gaps.retain(|k, _| older.contains(k));
        self.state.older = older;
        // Read whole, revisions included.
        self.upsert_all(messages);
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

    /// The oldest message of chat `k` held after `boundary`, to ask before.
    fn frontier(&self, k: &str, boundary: u64) -> Option<String> {
        self.state
            .messages
            .get(k)?
            .iter()
            .filter(|m| sent(m) && sort_key(m) > boundary)
            .min_by_key(|m| sort_key(m))
            .map(|m| m.id.clone())
    }

    /// Asks for the messages of a gap in chat `k` down to `boundary`.
    fn fill_gap(&mut self, k: &str, boundary: u64) -> Vec<Effect> {
        if self.state.fetching.contains(k) {
            return vec![];
        }
        let Some(before) = self.frontier(k, boundary) else {
            self.state.gaps.remove(k);
            return vec![];
        };
        self.state.fetching.insert(k.to_owned());
        vec![Effect::Older {
            topic: (k != ROOT).then(|| k.to_owned()),
            before,
        }]
    }

    /// An `older` page: its messages join the chat; a gap it has not reached
    /// the end of asks for the next.
    fn apply_older(&mut self, frame: &Value) -> Vec<Effect> {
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
        let oldest = messages.iter().map(sort_key).min();
        // The flags change what the chat draws above its messages.
        self.changes.chat(&k).reordered = true;
        self.upsert_all(messages);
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
        let before = self
            .state
            .messages
            .get(&k)
            .into_iter()
            .flatten()
            .filter(|m| sent(m))
            .min_by_key(|m| sort_key(m))
            .map_or_else(String::new, |m| m.id.clone());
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

    fn apply_event(&mut self, frame: &Value, index: Option<usize>) -> Vec<Effect> {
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
                    let held = topic
                        .fleet_key
                        .as_deref()
                        .and_then(|fleet_key| self.state.unclaimed.remove(fleet_key))
                        .map(|held| retopic(held, &topic.id).collect::<Vec<_>>());
                    self.state.topics.insert(topic.id.clone(), topic);
                    if let Some(held) = held {
                        self.upsert_all(held);
                    }
                }
            }
            "project_files" => return vec![Effect::ProjectFiles(index)],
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
                    && !message.is_blank()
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
                self.upsert_all(messages_of(frame.get("messages")));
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
    fn apply_copy(&mut self, frame: &Value) {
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

    // MARK: Messages

    pub fn find(&self, topic: Option<&str>, id: &str) -> Option<&Message> {
        self.state
            .messages
            .get(&key(topic))?
            .iter()
            .find(|m| m.id == id)
    }

    pub fn list(&self, k: &str) -> &[Message] {
        self.state.messages.get(k).map_or(&[], Vec::as_slice)
    }

    /// The owner's message sent under `client_id`, its local placeholder or the server's copy.
    pub fn find_local(&self, client_id: &str) -> Option<&Message> {
        self.state
            .messages
            .values()
            .flatten()
            .find(|m| m.from == Sender::Owner && m.client_id.as_deref() == Some(client_id))
    }

    /// Content keys (`same`) of the messages held, each with its chat's
    /// conversation (`app_wire::known_key`), newest first, at most `limit`: a
    /// `hello` lists them as `known`, so a snapshot leaves out the transcript
    /// history held here, never the same text in another chat.
    pub fn known_keys(&self, limit: usize) -> Vec<String> {
        let mut all: Vec<&Message> = self.state.messages.values().flatten().collect();
        all.sort_by_key(|a| std::cmp::Reverse(a.ts));
        all.into_iter()
            .flat_map(|m| {
                let conversation = m.topic.as_deref().map_or("", |topic| {
                    self.state
                        .topics
                        .get(topic)
                        .and_then(|t| t.fleet_key.as_deref())
                        .unwrap_or(topic)
                });
                m.same
                    .iter()
                    .flatten()
                    .map(move |key| vendetta_app_wire::known_key(conversation, key))
            })
            .take(limit)
            .collect()
    }

    /// When a chat was last active, as the list orders it: its newest
    /// message's time, else when it was made.
    pub fn activity(&self, topic: &Topic) -> i64 {
        self.list(&topic.id)
            .last()
            .map_or(topic.created_ms, |m| m.ts)
    }

    /// What a chat's row says under its title while its agent is in
    /// `state`, from its newest message; none while it has none.
    pub fn row_preview(&self, topic: Option<&str>, state: AgentState) -> Option<String> {
        self.list(&key(topic)).last().map(|m| m.row_preview(state))
    }

    /// A message as the chat shows it: a held one, or by `id~index` one of
    /// a running turn's responses (`Message::displayed`).
    pub fn shown(&self, topic: Option<&str>, id: &str) -> Option<Message> {
        if let Some(message) = self.find(topic, id) {
            return Some(message.clone());
        }
        let (held, index) = id.rsplit_once('~')?;
        let index: usize = index.parse().ok()?;
        let message = self.find(topic, held)?;
        let count = message.responses.as_ref().map_or(0, Vec::len);
        (index < count).then(|| message.displayed().swap_remove(index))
    }

    /// The prose a shown message reads aloud; with `tool_calls` hidden, a
    /// response without its tool lines, as the chat shows it.
    pub fn spoken_text(&self, topic: Option<&str>, id: &str, tool_calls: bool) -> String {
        let Some(mut message) = self.shown(topic, id) else {
            return String::new();
        };
        if !tool_calls && message.step {
            message.text = crate::markdown::without_tool_calls(&message.text);
        }
        message.spoken_text()
    }

    fn update(&mut self, topic: Option<&str>, id: &str, change: impl FnOnce(&mut Message)) {
        let k = key(topic);
        let Some(message) = self
            .state
            .messages
            .get_mut(&k)
            .and_then(|l| l.iter_mut().find(|m| m.id == id))
        else {
            return;
        };
        change(message);
        self.changes.chat(&k).updated.insert(id.to_owned());
    }

    fn update_local(&mut self, client_id: &str, change: impl FnOnce(&mut Message)) {
        for (k, list) in self.state.messages.iter_mut() {
            if let Some(message) = list
                .iter_mut()
                .find(|m| m.client_id.as_deref() == Some(client_id) && m.from == Sender::Owner)
            {
                change(message);
                let id = message.id.clone();
                self.changes
                    .messages
                    .entry(k.clone())
                    .or_default()
                    .updated
                    .insert(id);
                return;
            }
        }
    }

    /// Inserts or replaces each message in order by ID; owner echoes replace
    /// their local placeholder. Each chat's list is sorted at most once.
    pub fn upsert_all(&mut self, incoming: Vec<Message>) {
        let mut batches: Vec<(String, Vec<Message>)> = Vec::new();
        for message in incoming {
            let k = key(message.topic.as_deref());
            match batches.iter_mut().find(|(b, _)| *b == k) {
                Some((_, batch)) => batch.push(message),
                None => batches.push((k, vec![message])),
            }
        }
        for (k, batch) in batches {
            let mut list = self.state.messages.remove(&k).unwrap_or_default();
            let change = self.changes.messages.entry(k.clone()).or_default();
            // A large batch looks up IDs and live content by hash, built once.
            let hashed = batch.len() >= 16;
            let mut positions: Option<HashMap<String, usize>> = None;
            let mut live: Option<HashSet<String>> = None;
            let mut sorted = true;
            let mut removed = false;
            let mut appended: Vec<String> = Vec::new();
            fn position(
                list: &[Message],
                positions: &mut Option<HashMap<String, usize>>,
                hashed: bool,
                id: &str,
            ) -> Option<usize> {
                if !hashed {
                    return list.iter().position(|m| m.id == id);
                }
                positions
                    .get_or_insert_with(|| {
                        list.iter()
                            .enumerate()
                            .map(|(i, m)| (m.id.clone(), i))
                            .collect()
                    })
                    .get(id)
                    .copied()
            }
            for mut message in batch {
                // Nothing to show; an edit that empties a message removes it.
                if message.is_blank() {
                    if let Some(index) = position(&list, &mut positions, hashed, &message.id) {
                        list.remove(index);
                        positions = None;
                        removed = true;
                    }
                    continue;
                }
                // Transcript history and live delivery can carry the same message.
                if message.history {
                    let repeats = if hashed {
                        let live = live.get_or_insert_with(|| {
                            list.iter()
                                .filter(|m| !m.history)
                                .flat_map(|m| m.same.iter().flatten().cloned())
                                .collect()
                        });
                        message.same.iter().flatten().any(|s| live.contains(s))
                    } else {
                        list.iter().any(|m| !m.history && same_content(m, &message))
                    };
                    if repeats {
                        // A corrected copy of a history message that matches a live one also retires the earlier copy.
                        if let Some(index) = position(&list, &mut positions, hashed, &message.id)
                            && list[index].history
                        {
                            list.remove(index);
                            positions = None;
                            removed = true;
                        }
                        continue;
                    }
                } else if message.same.as_ref().is_some_and(|s| !s.is_empty()) {
                    let before = list.len();
                    list.retain(|m| !(m.history && same_content(m, &message)));
                    if list.len() != before {
                        positions = None;
                        removed = true;
                    }
                    if let Some(live) = live.as_mut() {
                        live.extend(message.same.iter().flatten().cloned());
                    }
                }
                if let Some(index) = position(&list, &mut positions, hashed, &message.id) {
                    let previous = &list[index];
                    if message.from == Sender::Owner {
                        message.delivery = delivery(previous, &message);
                        message.reason = reason(previous, &message);
                    }
                    if sort_key(previous) != sort_key(&message) {
                        sorted = false;
                    }
                    change.updated.insert(message.id.clone());
                    list[index] = message;
                    continue;
                }
                if message.from == Sender::Owner
                    && let Some(client) = message.client_id.clone()
                    && let Some(index) = list.iter().position(|m| {
                        m.client_id.as_deref() == Some(&client) && m.from == Sender::Owner
                    })
                {
                    message.delivery = delivery(&list[index], &message);
                    message.reason = reason(&list[index], &message);
                    list.remove(index);
                    positions = None;
                    removed = true;
                }
                if list
                    .last()
                    .is_some_and(|last| sort_key(last) > sort_key(&message))
                {
                    sorted = false;
                }
                if let Some(positions) = positions.as_mut() {
                    positions.insert(message.id.clone(), list.len());
                }
                appended.push(message.id.clone());
                list.push(message);
            }
            if !sorted {
                list.sort_by_key(sort_key);
            }
            let trimmed = list.len() > MAX_MESSAGES;
            if trimmed {
                list.drain(..list.len() - MAX_MESSAGES);
            }
            if removed || !sorted || trimmed {
                change.reordered = true;
                change.updated.extend(appended);
            } else {
                change.appended.extend(appended);
            }
            if !list.is_empty() {
                self.state.messages.insert(k, list);
            } else if change.updated.is_empty() && change.appended.is_empty() && !change.reordered {
                // Nothing held and nothing changed: no change to report.
                self.changes.messages.remove(&k);
            } else {
                self.changes.chat(&k).reordered = true;
            }
        }
    }

    /// A local placeholder for a message being sent, with the sending fields
    /// of a wire message (`topic`, `ts`, `kind`, `text`, `blobs`, `reply_to`,
    /// `page`, `marks`, `marked`, `spoken`).
    pub fn add_outgoing(&mut self, client_id: &str, outgoing: &Value) -> bool {
        let mut fields = outgoing.as_object().cloned().unwrap_or_default();
        fields.insert("id".into(), format!("local-{client_id}").into());
        fields.insert("from".into(), "owner".into());
        fields.insert("format".into(), "plain".into());
        fields.insert("client_id".into(), client_id.into());
        fields.entry("kind").or_insert("text".into());
        fields.entry("text").or_insert("".into());
        let Some(mut message) = Message::from_json(Value::Object(fields)) else {
            return false;
        };
        message.delivery = Some(Delivery::Sending);
        self.upsert_all(vec![message]);
        true
    }

    fn confirm_sent(&mut self, client_id: &str, id: &str) {
        for (k, list) in self.state.messages.iter_mut() {
            let Some(index) = list
                .iter()
                .position(|m| m.client_id.as_deref() == Some(client_id) && m.from == Sender::Owner)
            else {
                continue;
            };
            if list
                .iter()
                .any(|m| m.id == id && m.client_id.as_deref() != Some(client_id))
            {
                return;
            }
            let message = &mut list[index];
            if message.id.starts_with("local-") {
                message.id = id.to_owned();
            }
            // Vendetta took it, whatever this device last feared.
            if message.delivery == Some(Delivery::Failed) {
                message.delivery = Some(Delivery::Queued);
                message.error = None;
            } else {
                message.delivery = later(message.delivery, Some(Delivery::Queued));
            }
            list.sort_by_key(sort_key);
            let change = self.changes.messages.entry(k.clone()).or_default();
            change.reordered = true;
            change.updated.insert(id.to_owned());
            return;
        }
    }

    /// Sends still waiting to hear whether Vendetta took them, but for those
    /// `keep` names, become failed: the web's uploads go on across a new
    /// connection and send once they end. Returns their client IDs.
    pub fn fail_unconfirmed_except(&mut self, keep: &[String]) -> Vec<String> {
        let mut failed = Vec::new();
        for (k, list) in self.state.messages.iter_mut() {
            for m in list.iter_mut().filter(|m| {
                m.from == Sender::Owner
                    && m.delivery == Some(Delivery::Sending)
                    && !m.client_id.as_ref().is_some_and(|id| keep.contains(id))
            }) {
                m.delivery = Some(Delivery::Failed);
                m.error = Some(UNCONFIRMED.to_owned());
                failed.extend(m.client_id.clone());
                self.changes
                    .messages
                    .entry(k.clone())
                    .or_default()
                    .updated
                    .insert(m.id.clone());
            }
        }
        failed
    }

    /// Removes these messages, such as a terminal snapshot the app showed in a sheet.
    pub fn remove(&mut self, topic: Option<&str>, ids: &[String]) {
        let k = key(topic);
        let Some(list) = self.state.messages.get_mut(&k) else {
            return;
        };
        let before = list.len();
        list.retain(|m| !ids.contains(&m.id));
        if list.len() == before {
            return;
        }
        if list.is_empty() {
            self.state.messages.remove(&k);
        }
        self.changes.chat(&k).reordered = true;
    }

    /// Removes a failed message, as the owner discarded it or it goes again under its ID.
    pub fn discard(&mut self, client_id: &str) {
        let keys: Vec<String> = self.state.messages.keys().cloned().collect();
        for k in keys {
            let list = self.state.messages.get_mut(&k).expect("a held chat");
            let before = list.len();
            list.retain(|m| {
                !(m.client_id.as_deref() == Some(client_id) && m.delivery == Some(Delivery::Failed))
            });
            if list.len() != before {
                if list.is_empty() {
                    self.state.messages.remove(&k);
                }
                self.changes.chat(&k).reordered = true;
            }
        }
    }

    /// Forgets the queued messages a server restart dropped from a chat,
    /// as the owner queued them again or let them go.
    pub fn forget_dropped(&mut self, topic: &str) -> Vec<wire::QueueItem> {
        let items = self.state.dropped.remove(topic).unwrap_or_default();
        if !items.is_empty() {
            self.changes.dropped = true;
        }
        items
    }

    // MARK: Reading

    pub fn read_marker(&self, topic: Option<&str>) -> u64 {
        match topic {
            Some(topic) => self.state.topics.get(topic).map_or(0, |t| t.read),
            None => self.state.root_read,
        }
    }

    pub fn mark_read(&mut self, topic: Option<&str>, upto: u64) {
        match topic {
            Some(topic) => {
                if let Some(current) = self.state.topics.get_mut(topic)
                    && upto > current.read
                {
                    current.read = upto;
                    self.changes.topics.insert(topic.to_owned());
                }
            }
            None => self.state.root_read = self.state.root_read.max(upto),
        }
    }

    /// The marker that would mark everything read, if it is past the current one.
    pub fn unread_upto(&self, topic: Option<&str>) -> Option<u64> {
        let newest = self
            .list(&key(topic))
            .iter()
            .rev()
            .find(|m| m.from == Sender::Agent && m.numeric_id() > 0)?;
        (newest.numeric_id() > self.read_marker(topic)).then(|| newest.numeric_id())
    }

    /// Marks everything read and returns the server marker to send, if it advanced.
    pub fn mark_all_read(&mut self, topic: Option<&str>) -> Option<u64> {
        let upto = self.unread_upto(topic)?;
        self.mark_read(topic, upto);
        Some(upto)
    }

    pub fn unread(&self, topic: Option<&str>) -> usize {
        let read = self.read_marker(topic);
        let mut count = 0;
        // Lists are in ID order: everything before the first read message is read.
        for message in self.list(&key(topic)).iter().rev() {
            let id = message.numeric_id();
            if id > 0 && id <= read {
                break;
            }
            // A Progress card or update, or a worker's note, counts as read.
            if message.from == Sender::Agent
                && !message.history
                && !message.quiet
                && !matches!(
                    message.format,
                    crate::models::Format::ProgressCard | crate::models::Format::ProgressUpdate
                )
                && id > read
            {
                count += 1;
            }
        }
        count
    }

    // MARK: Saving

    /// Everything but the messages, as saved: live state (tool calls, pending
    /// reloads, admin) is never saved.
    pub fn save_meta(&self) -> String {
        let mut state = self.state.clone();
        state.format = FORMAT;
        state.features.admin = false;
        for topic in state.topics.values_mut() {
            topic.tools.clear();
            topic.subagents.clear();
            topic.reload_pending = false;
            topic.stale_ms = None;
            topic.limit_resets_ms = None;
            topic.background_jobs = None;
            topic.background_since_ms = None;
            topic.turn_started_ms = None;
            topic.stopping_ms = None;
            topic.stale_build = None;
            topic.history = None;
            topic.ended = None;
        }
        serde_json::to_string(&state).unwrap_or_default()
    }

    /// One chat's messages, as saved.
    pub fn save_chat(&self, k: &str) -> String {
        serde_json::to_string(self.list(k)).unwrap_or_default()
    }

    /// Replaces the state held with a saved one; false when it cannot be read
    /// or was saved in another format, and the state starts over.
    pub fn load_meta(&mut self, json: &str) -> bool {
        match serde_json::from_str::<State>(json) {
            Ok(state) if state.format == FORMAT => {
                self.state = state;
                self.changes = Changes::default();
                true
            }
            _ => {
                self.state = State::default();
                false
            }
        }
    }

    /// One saved chat's messages; false when they cannot be read.
    pub fn load_chat(&mut self, k: &str, json: &str) -> bool {
        match serde_json::from_str::<Vec<Message>>(json) {
            Ok(list) if !list.is_empty() => {
                self.state.messages.insert(k.to_owned(), list);
                true
            }
            _ => false,
        }
    }
}

/// Messages moved to the chat `to`.
fn retopic(messages: Vec<Message>, to: &str) -> impl Iterator<Item = Message> + '_ {
    messages.into_iter().map(move |mut message| {
        message.topic = Some(to.to_owned());
        message
    })
}
