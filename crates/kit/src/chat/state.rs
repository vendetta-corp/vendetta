//! Core chat state types, change reports, effects, and pure wire helpers.

use crate::models::{Delivery, Message, Sender, Topic};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use vendetta_app_wire as wire;

pub const ROOT: &str = "";
pub const MAX_MESSAGES: usize = 1500;
/// What a send says when nothing confirmed it: the connection that carried
/// it dropped, or the app ended, before Vendetta said whether it took it.
pub const UNCONFIRMED: &str = "Not confirmed";
/// The chat's server, as `Message::went_to` names it; any other goes by its worker ID.
pub const PAIRED: &str = "";
/// The chat a message was put in another from (`Chat::place`), as `Message::went_to` names it: one
/// written there may have run, under an ID it no longer has.
pub const PLACED: &str = "placed";
/// In `Message::went_to`: its row says that nobody knows whether it arrived. Under its ID it runs
/// no more.
pub const UNKNOWN: &str = "unknown";
/// The saved state's format; a state saved in another one starts over from the server.
pub const FORMAT: u32 = 4;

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
    /// It judges a send that comes again by its `ago_ms`.
    pub send_age: bool,
    /// It tells a reply as it is written.
    pub live_text: bool,
}

impl Features {
    pub(super) fn apply(&mut self, features: wire::Features) {
        self.personal_hub = features.personal_hub;
        self.narration = features.narration;
        self.narration_rewrite = features.narration_rewrite;
        self.transcription = features.transcription;
        if features.voice_max_seconds > 0 {
            self.voice_max_seconds = Some(features.voice_max_seconds);
        }
        self.web_push_key = features.web_push_key;
        self.admin = features.admin;
        self.send_age = features.send_age;
        self.live_text = features.live_text;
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
    /// Where what came after each gap begins, by its order: its next page goes before it.
    #[serde(default)]
    pub gap_ends: BTreeMap<String, (u64, String)>,
    /// Chats whose gap may hold several, with messages between: only its pages say where it ends.
    #[serde(default)]
    pub unsure: BTreeSet<String>,
    /// Chats some of whose messages came before their history was read, from which one on, by its
    /// order, and whether the connection was lost since: these say nothing of what is missing.
    #[serde(default)]
    pub early: BTreeMap<String, (u64, bool)>,
    /// Chats with an `older` request on its way on this connection.
    #[serde(skip)]
    pub fetching: BTreeSet<String>,
    /// Of those, the ones to ask again: the server read older messages meanwhile.
    #[serde(skip)]
    pub refetch: BTreeSet<String>,
    /// The oldest message the server brought of a chat, by its order, where the chat doesn't hold it: it
    /// draws nothing of it, or shows it as a live one: the next page goes on from there.
    #[serde(skip)]
    pub reached: HashMap<String, (u64, String)>,
    /// Chats a snapshot left a gap in, by the order of the newest message held
    /// before it: `older` pages fill it down to there.
    #[serde(default)]
    pub gaps: BTreeMap<String, u64>,
    /// Messages of chats a snapshot left out, by `fleet_key` (`#ID` for one without),
    /// while the server names no chat by that key: the first chat it names by it takes
    /// them. Saved are only the owner's no server confirmed (`Chat::unplaced`).
    #[serde(default, serialize_with = "unconfirmed_alone")]
    pub unclaimed: HashMap<String, Vec<Message>>,
    /// The titles of those chats.
    #[serde(default)]
    pub unclaimed_titles: HashMap<String, String>,
    /// `Topic::unnamed` of those chats that had one.
    #[serde(skip)]
    pub unclaimed_unnamed: HashMap<String, u64>,
    /// The chat list in the server's order (docs/app-protocol.md, Chat list),
    /// from the snapshot, `welcome`, and the `list` event.
    #[serde(default)]
    pub list: wire::ChatList,
    /// The owner's pins, from the snapshot and the `pinned` event.
    #[serde(default)]
    pub pinned: Pinned,
    /// What the server says of each chat drawn from the message log, by topic.
    #[serde(default)]
    pub lines: BTreeMap<String, wire::ChatLine>,
    /// Chats that had messages as they got their `log`: drawn from those until its rows are read.
    #[serde(default)]
    pub unswitched: BTreeSet<String>,
    /// What agents write now, by topic: only while this device shows the chat, and never saved.
    #[serde(skip)]
    pub written: HashMap<String, Vec<super::written::Written>>,
}

/// The owner's pins (docs/app-protocol.md, `pinned`).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Pinned {
    /// Topic IDs, in the order pinned.
    #[serde(default)]
    pub agents: Vec<String>,
    /// Project names, in pin order.
    #[serde(default)]
    pub projects: Vec<String>,
}

/// Reads a `list` value, `{master?, sections}`; none, or one that does not
/// read, is the empty list.
pub fn read_list(value: Option<&Value>) -> wire::ChatList {
    value
        .and_then(|v| wire::ChatList::deserialize(v).ok())
        .unwrap_or_default()
}

impl Pinned {
    /// Reads a `pinned` value, `{agents, projects}`; none is no pins.
    pub fn read(value: Option<&Value>) -> Self {
        Pinned {
            agents: each::<String>(value.and_then(|v| v.get("agents"))),
            projects: each::<String>(value.and_then(|v| v.get("projects"))),
        }
    }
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
    /// What `Chat::unplaced` lists.
    pub unplaced: bool,
    pub progress: bool,
    pub list: bool,
    pub pinned: bool,
    pub messages: BTreeMap<String, ChatChange>,
}

impl Changes {
    pub(super) fn chat(&mut self, k: &str) -> &mut ChatChange {
        self.messages.entry(k.to_owned()).or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.topics.is_empty()
            && !self.groups
            && !self.queues
            && !self.dropped
            && !self.unplaced
            && !self.progress
            && !self.list
            && !self.pinned
            && self.messages.is_empty()
    }
}

/// A message of the owner's whose chat the server doesn't list (`Chat::unplaced`).
#[derive(Clone, Debug)]
pub struct Unplaced {
    /// Its chat's title.
    pub chat: String,
    pub message: Message,
}

fn unconfirmed_alone<S: serde::Serializer>(
    unclaimed: &HashMap<String, Vec<Message>>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let kept = unclaimed.iter().filter_map(|(key, held)| {
        let waiting: Vec<&Message> = held
            .iter()
            .filter(|m| m.is_unconfirmed() || m.keeps())
            .collect();
        (!waiting.is_empty()).then_some((key, waiting))
    });
    serializer.collect_map(kept)
}

/// What a frame asks of the app.
#[derive(Clone, Debug, PartialEq)]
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
    // What a passed frame asks, read by `crate::passed::expand` for the apps.
    /// The server refused this connection or a frame: `unauthorized` and `pairing` need a new pairing.
    Rejected {
        code: String,
        message: String,
    },
    /// `warning`: the press it answers did nothing, or its outcome is unknown.
    Toast {
        text: String,
        warning: bool,
    },
    /// A fetched blob, its data in base64.
    Blob {
        id: String,
        mime: String,
        data: String,
        file_name: Option<String>,
    },
    /// The task list, pushed whole: the event's index, as `Pass`.
    Tasks(Option<usize>),
    /// A request the server could not read failed.
    RequestFailed {
        request: String,
        message: String,
    },
    /// The reply to a request.
    Result(RequestResult),
    /// One piece of a narration's audio, in base64, with the server's
    /// estimate of the whole reading's seconds at 1×; its result follows the last.
    NarrationPart {
        request: String,
        index: u32,
        mime: String,
        data: String,
        length: Option<f64>,
    },
    PushRegistered,
    WebPushRegistered,
    WebPushUnregistered,
    /// A project record changed: the projects are read again.
    Projects,
}

/// The reply to a request, as both apps settle it.
#[derive(Clone, Debug, PartialEq)]
pub struct RequestResult {
    pub request: String,
    pub ok: bool,
    /// Why it failed.
    pub message: Option<String>,
    /// It reached Vendetta but nobody knows whether it took effect.
    pub uncertain: bool,
    /// Refused because too many requests already wait: it ran nothing.
    pub busy: bool,
    /// The worker refused it for a project sandbox (`Refusal`'s code): nothing reached it.
    pub reason: Option<String>,
    /// What it answered: its `value`, a page's `data`, or for narration,
    /// transcription, queue, and media results the frame whole.
    pub value: Value,
}

pub(super) fn text(frame: &Value, field: &str) -> Option<String> {
    frame.get(field)?.as_str().map(str::to_owned)
}

pub(super) fn seq_of(frame: &Value) -> Option<u64> {
    frame.get("seq")?.as_f64().map(|n| n as u64)
}

/// A decimal ID the server may send as a string or a number.
pub(super) fn id(frame: &Value, field: &str) -> Option<String> {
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
pub(super) fn each<T: serde::de::DeserializeOwned>(value: Option<&Value>) -> Vec<T> {
    value
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(|v| T::deserialize(v).ok()).collect())
        .unwrap_or_default()
}

pub(super) fn messages_of(value: Option<&Value>) -> Vec<Message> {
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

pub(super) fn has_null(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.values().any(|v| v.is_null() || has_null(v)),
        Value::Array(list) => list.iter().any(has_null),
        _ => false,
    }
}

pub(crate) fn strip_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(strip_nulls);
        }
        Value::Array(list) => list.iter_mut().for_each(strip_nulls),
        _ => {}
    }
}

pub(super) fn awaiting_key(topic: Option<&str>, id: &str) -> String {
    format!("{}\n{id}", key(topic))
}

/// A message the server sent, not a local placeholder.
pub(super) fn sent(message: &Message) -> bool {
    message.numeric_id() > 0
}

pub(super) fn sort_key(message: &Message) -> u64 {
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

pub(super) fn later(left: Option<Delivery>, right: Option<Delivery>) -> Option<Delivery> {
    if rank(left) >= rank(right) {
        left
    } else {
        right
    }
}

/// An owner message's delivery as a new copy of it arrives. The server's own
/// copy means the server has it, whatever this device last feared.
pub(super) fn delivery(previous: &Message, incoming: &Message) -> Option<Delivery> {
    if previous.delivery == Some(Delivery::Failed) && !incoming.id.starts_with("local-") {
        return incoming.delivery;
    }
    later(previous.delivery, incoming.delivery)
}

/// Why an owner message was refused, or what it waits for, as a new copy of it arrives.
pub(super) fn reason(previous: &Message, incoming: &Message) -> Option<String> {
    if incoming.delivery != Some(Delivery::Rejected) {
        let waits = incoming.receipt == Some(wire::Receipt::Waiting);
        return incoming.reason.clone().filter(|_| waits);
    }
    incoming.reason.clone().or_else(|| previous.reason.clone())
}

/// A live agent message with an alert its earlier copy lacked.
pub(super) fn brings_alert(message: &Message, previous: Option<&Message>) -> bool {
    message.from == Sender::Agent
        && message.alert.is_some()
        && !message.history
        && previous.is_none_or(|p| p.alert.is_none())
}

/// `held` with what follows its first `from` replaced by `added`.
fn spliced<T: Clone + Default>(held: &[T], from: usize, added: &[T]) -> Vec<T> {
    let mut next = held[..from.min(held.len())].to_vec();
    if !added.is_empty() {
        next.resize(from, T::default());
        next.extend_from_slice(added);
    }
    next
}

/// The message a progress change makes of `held`, when `held` is at its
/// base, is a running turn, and has the responses it keeps.
pub(super) fn applied(delta: &wire::ProgressDelta, held: &Message) -> Option<Message> {
    let responses = held.responses.as_deref().unwrap_or_default();
    let from = delta.from as usize;
    if held.rev != delta.base || held.format != wire::TextFormat::Progress || from > responses.len()
    {
        return None;
    }
    let mut next = held.clone();
    let mut added = delta.responses.clone();
    let marks = crate::live_edits::strip(&mut added, delta.from);
    next.responses = Some(responses[..from].iter().cloned().chain(added).collect());
    next.tool_keys
        .retain(|(response, ..)| (*response as usize) < from);
    next.tool_keys.extend(marks);
    for edit in &delta.edits {
        match next.edits.iter_mut().find(|held| held.key == edit.key) {
            Some(held) => {
                held.status = edit.status;
                if !edit.files.is_empty() {
                    held.files = edit.files.clone();
                }
            }
            // A status for a change never held has nothing to show a card with.
            None if !edit.files.is_empty() => next.edits.push(edit.clone()),
            None => {}
        }
    }
    if delta.edits_link.is_some() {
        next.edits_link = delta.edits_link.clone();
    }
    let same = held.same.as_deref().unwrap_or_default();
    next.same = Some(same.iter().take(from).chain(&delta.same).cloned().collect());
    // One for each response, or none at all.
    next.sources = spliced(&held.sources, from, &delta.sources);
    next.said_ms = spliced(&held.said_ms, from, &delta.said);
    next.thinking = (!delta.thinking.is_empty()).then(|| delta.thinking.clone());
    next.links = (!delta.links.is_empty()).then(|| delta.links.clone());
    next.refs = (!delta.refs.is_empty()).then(|| delta.refs.clone());
    next.rev = delta.rev;
    next.edited = Some(delta.edited);
    Some(next)
}
