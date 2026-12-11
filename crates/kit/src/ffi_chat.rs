//! The chat engine for the iOS kit, through UniFFI: one `ChatEngine` the app
//! owns, and after each call a `KitReport` of what changed, with the changed
//! chats, messages, and topics as records. Parts of a message few carry
//! (a Progress card, a question, marks) travel as wire JSON, decoded only for those.
use crate::chat::{self, Chat, ChatChange, Effect};
use crate::models::{Message, Picture, Topic};
use crate::rows;
use serde::Serialize;
use std::sync::{Arc, Mutex};
use vendetta_app_wire as wire;

fn name<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn some_json<T: Serialize>(value: &Option<T>) -> Option<String> {
    value.as_ref().map(json)
}

fn flat(pairs: &[[u32; 2]]) -> Vec<u32> {
    pairs.iter().flatten().copied().collect()
}

#[derive(uniffi::Record)]
pub struct KitChoice {
    pub text: String,
    pub data: String,
    pub role: Option<String>,
}

#[derive(uniffi::Record)]
pub struct KitTrack {
    pub id: String,
    pub file_name: String,
    pub role: String,
    pub label: String,
    pub language: Option<String>,
    pub cues: u32,
}

#[derive(uniffi::Record)]
pub struct KitBlob {
    pub id: String,
    pub mime: String,
    pub size: u32,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub file_name: Option<String>,
    pub duration: Option<u32>,
    pub duration_ms: Option<u32>,
    pub frame_rate: Option<f64>,
    pub subtitles: Vec<KitTrack>,
}

#[derive(uniffi::Record)]
pub struct KitTimer {
    pub id: String,
    pub ends_ms: i64,
    pub state: String,
}

/// A message as the app holds it; `plan`, `progress`, `progress_update`,
/// `progress_item`, `question`, `answered`, `approval`, `secret`, `refs`,
/// `origin`, `marks`, `spoken`, `page_marks`, `mentions`, and `note` as their JSON.
#[derive(uniffi::Record)]
pub struct KitMessage {
    pub id: String,
    pub topic: Option<String>,
    pub from: String,
    pub ts: i64,
    pub kind: String,
    pub text: String,
    pub format: String,
    pub bold: Vec<u32>,
    pub buttons: Vec<Vec<KitChoice>>,
    pub reply_prompt: bool,
    pub reply_to: Option<String>,
    pub blobs: Vec<KitBlob>,
    pub client_id: Option<String>,
    pub edited: Option<i64>,
    pub delivery: Option<String>,
    pub receipt: Option<String>,
    pub cancellable: bool,
    pub error: Option<String>,
    pub reason: Option<String>,
    pub refusal: Option<String>,
    pub history: bool,
    /// A worker's note, or a muted chat's message: never unread.
    pub quiet: bool,
    pub transcript: Option<String>,
    pub interrupted: bool,
    pub responses: Option<Vec<String>>,
    pub thinking: Option<Vec<u32>>,
    pub progress: Option<String>,
    pub progress_update: Option<String>,
    pub progress_item: Option<String>,
    pub question: Option<String>,
    pub answered: Option<String>,
    pub approval: Option<String>,
    pub secret: Option<String>,
    pub links: Option<Vec<String>>,
    pub same: Option<Vec<String>>,
    pub alert: Option<String>,
    pub page: Option<String>,
    pub timer: Option<KitTimer>,
    pub anchor: Option<String>,
    pub refs: Option<String>,
    pub origin: Option<String>,
    pub marks: Option<String>,
    pub marked: Option<Vec<KitBlob>>,
    pub spoken: Option<String>,
    pub page_marks: Option<String>,
    pub mentions: Option<String>,
    pub note: Option<String>,
    pub rev: u64,
}

/// Messages packed for the app to read in one pass: each field in the order
/// `Message`'s are declared, little-endian; a string is its UTF-8 length
/// (u32) and bytes; an optional value a 0 or 1 byte before it; a list its
/// count (u32) and items; `plan`, `progress`, `progress_update`, `progress_item`, `question`, `answered`, `approval`, `secret`, `refs`, `origin`,
/// `marks`, `spoken`, `page_marks`, `mentions`, and `note` as their JSON. After `rev`, what the kit works
/// out of it: `is_own`, `offers_send_again`, `resend_text`, `is_status`,
/// `may_be_spoken`, and `is_thinking` and `step` (a shown response's).
/// VendettaKit's `Pack` reads it.
struct Pack(Vec<u8>);

impl Pack {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f64(&mut self, v: f64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn bool(&mut self, v: bool) {
        self.u8(v as u8);
    }
    fn str(&mut self, v: &str) {
        self.u32(v.len() as u32);
        self.0.extend_from_slice(v.as_bytes());
    }
    fn opt<T>(&mut self, v: Option<T>, f: impl FnOnce(&mut Self, T)) {
        match v {
            Some(v) => {
                self.u8(1);
                f(self, v);
            }
            None => self.u8(0),
        }
    }
    fn ostr(&mut self, v: Option<&str>) {
        self.opt(v, |p, v| p.str(v));
    }
    fn ou32(&mut self, v: Option<u32>) {
        self.opt(v, |p, v| p.u32(v));
    }
    fn list<T>(&mut self, items: &[T], mut f: impl FnMut(&mut Self, &T)) {
        self.u32(items.len() as u32);
        for item in items {
            f(self, item);
        }
    }
    fn json<T: Serialize>(&mut self, v: Option<&T>) {
        self.ostr(v.map(json).as_deref());
    }
    fn blob(&mut self, b: &wire::BlobRef) {
        self.str(&b.id);
        self.str(&b.mime);
        self.u32(b.size);
        self.ou32(b.width);
        self.ou32(b.height);
        self.ostr(b.file_name.as_deref());
        self.ou32(b.duration);
        self.ou32(b.duration_ms);
        self.opt(b.frame_rate, |p, v| p.f64(v));
        self.list(&b.subtitles, |p, t| {
            p.str(&t.id);
            p.str(&t.file_name);
            p.str(&name(&t.role));
            p.str(&t.label);
            p.ostr(t.language.as_deref());
            p.u32(t.cues);
        });
    }
    fn message(&mut self, m: &Message) {
        self.str(&m.id);
        self.ostr(m.topic.as_deref());
        self.bool(m.from == crate::models::Sender::Owner);
        self.i64(m.ts);
        self.str(&name(&m.kind));
        self.str(&m.text);
        self.str(&name(&m.format));
        self.list(&flat(&m.bold), |p, v| p.u32(*v));
        self.list(&m.buttons, |p, row| {
            p.list(row, |p, c| {
                p.str(&c.text);
                p.str(&c.data);
                p.ostr(c.role.as_ref().map(name).as_deref());
            })
        });
        self.bool(m.reply_prompt);
        self.ostr(m.reply_to.as_deref());
        self.list(&m.blobs, |p, b| p.blob(b));
        self.ostr(m.client_id.as_deref());
        self.opt(m.edited, |p, v| p.i64(v));
        self.ostr(m.delivery.as_ref().map(name).as_deref());
        self.ostr(m.receipt.as_ref().map(name).as_deref());
        self.bool(m.cancellable);
        self.ostr(m.error.as_deref());
        self.ostr(m.reason.as_deref());
        self.ostr(m.refusal.as_ref().map(name).as_deref());
        self.bool(m.history);
        self.bool(m.quiet);
        self.ostr(m.transcript.as_deref());
        self.bool(m.interrupted);
        self.opt(m.responses.as_ref(), |p, list| {
            p.list(list, |p, s| p.str(s))
        });
        self.opt(m.thinking.as_ref(), |p, list| {
            p.list(list, |p, v| p.u32(*v))
        });
        self.json(m.progress.as_ref());
        self.json(m.progress_update.as_ref());
        self.json(m.progress_item.as_ref());
        self.json(m.question.as_ref());
        self.json(m.answered.as_ref());
        self.json(m.approval.as_ref());
        self.json(m.secret.as_ref());
        self.opt(m.links.as_ref(), |p, list| p.list(list, |p, s| p.str(s)));
        self.opt(m.same.as_ref(), |p, list| p.list(list, |p, s| p.str(s)));
        self.ostr(m.alert.as_ref().map(name).as_deref());
        self.ostr(m.page.as_deref());
        self.opt(m.timer.as_ref(), |p, t| {
            p.str(&t.id);
            p.i64(t.ends_ms);
            p.str(&name(&t.state));
        });
        self.ostr(m.anchor.as_deref());
        self.json(m.refs.as_ref());
        self.json(m.origin.as_ref());
        self.json(m.marks.as_ref());
        self.opt(m.marked.as_ref(), |p, list| p.list(list, |p, b| p.blob(b)));
        self.json(m.spoken.as_ref());
        self.json(m.page_marks.as_ref());
        self.json(m.mentions.as_ref());
        self.json(m.note.as_ref());
        self.0.extend_from_slice(&m.rev.to_le_bytes());
        // What the kit works out of it.
        self.bool(m.is_own());
        self.bool(m.offers_send_again());
        self.ostr(m.resend_text().as_deref());
        self.bool(m.is_status());
        self.bool(m.may_be_spoken());
        self.bool(m.is_thinking);
        self.bool(m.step);
    }
}

fn pack<'a>(messages: impl IntoIterator<Item = &'a Message>) -> Vec<u8> {
    let mut pack = Pack(Vec::new());
    for m in messages {
        pack.message(m);
    }
    pack.0
}

#[derive(uniffi::Record)]
pub struct KitTool {
    pub name: String,
    pub detail: Option<String>,
    pub done: bool,
}

#[derive(uniffi::Record)]
pub struct KitPin {
    pub page: String,
    pub title: String,
    pub blob: String,
}

/// A chat as the app holds it; `sandbox`, `worker`, `checkout`, `declared`,
/// `shared`, and `shares` as their wire JSON.
#[derive(uniffi::Record)]
pub struct KitTopic {
    pub id: String,
    pub title: String,
    pub state: String,
    pub group: Option<String>,
    pub master: bool,
    pub manager: bool,
    pub managers: Vec<String>,
    pub read: u64,
    pub created_ms: i64,
    pub emoji: Option<String>,
    pub image: Option<String>,
    /// `image` is the picture Vendetta drew, not one the owner set.
    pub generated: bool,
    pub tools: Vec<KitTool>,
    /// The working subagents, as their wire JSON array; none when empty.
    pub subagents: Option<String>,
    pub pins: Vec<KitPin>,
    pub muted: bool,
    pub kept: bool,
    pub reload_pending: bool,
    pub stale_ms: Option<i64>,
    pub limit_resets_ms: Option<i64>,
    pub background_jobs: Option<u32>,
    pub background_since_ms: Option<i64>,
    pub turn_started_ms: Option<i64>,
    pub stopping_ms: Option<i64>,
    /// `wire::StaleBuild` as JSON, while its agent runs an older build.
    pub stale_build: Option<String>,
    /// "failed" while its history could not be read, "retrying" after Retry.
    pub history: Option<String>,
    /// Why its exited conversation can't continue.
    pub ended: Option<String>,
    pub deletes_ms: Option<i64>,
    pub sandbox: Option<String>,
    pub worker: Option<String>,
    pub checkout: Option<String>,
    pub declared: Option<String>,
    pub shared: Option<String>,
    pub shares: Option<String>,
    /// The wire `Start`, as JSON; `start_view` words it.
    pub start: Option<String>,
    /// Its conversation's hash, while it has one.
    pub conversation: Option<String>,
    /// Its conversation as every endpoint of the fleet names it, for `kit_carry`.
    pub fleet_key: Option<String>,
}

fn topic(t: &Topic) -> KitTopic {
    let (emoji, image, generated) = match &t.picture {
        Some(Picture::Emoji(e)) => (Some(e.clone()), None, false),
        Some(Picture::Image(i)) => (None, Some(i.clone()), false),
        Some(Picture::Generated(i)) => (None, Some(i.clone()), true),
        None => (None, None, false),
    };
    KitTopic {
        id: t.id.clone(),
        title: t.title.clone(),
        state: t.state.name().to_owned(),
        group: t.group.clone(),
        master: t.master,
        manager: t.manager,
        managers: t.managers.clone(),
        read: t.read,
        created_ms: t.created_ms,
        emoji,
        image,
        generated,
        tools: t
            .tools
            .iter()
            .map(|c| KitTool {
                name: c.name.clone(),
                detail: c.detail.clone(),
                done: c.done,
            })
            .collect(),
        pins: t
            .pins
            .iter()
            .map(|p| KitPin {
                page: p.page.clone(),
                title: p.title.clone(),
                blob: p.blob.clone(),
            })
            .collect(),
        muted: t.muted,
        kept: t.kept,
        reload_pending: t.reload_pending,
        stale_ms: t.stale_ms,
        limit_resets_ms: t.limit_resets_ms,
        background_jobs: t.background_jobs,
        background_since_ms: t.background_since_ms,
        turn_started_ms: t.turn_started_ms,
        stopping_ms: t.stopping_ms,
        stale_build: some_json(&t.stale_build),
        history: t.history.map(|history| match history {
            wire::TopicHistory::Failed => "failed".to_owned(),
            wire::TopicHistory::Retrying => "retrying".to_owned(),
        }),
        ended: t.ended.clone(),
        deletes_ms: t.deletes_ms,
        subagents: (!t.subagents.is_empty()).then(|| json(&t.subagents)),
        sandbox: some_json(&t.sandbox),
        worker: some_json(&t.worker),
        checkout: some_json(&t.checkout),
        declared: some_json(&t.declared),
        shared: some_json(&t.shared),
        shares: (!t.shares.is_empty()).then(|| json(&t.shares)),
        start: some_json(&t.start),
        conversation: t.conversation.clone(),
        fleet_key: t.fleet_key.clone(),
    }
}

#[derive(uniffi::Record)]
pub struct KitProjectGroup {
    pub id: String,
    pub name: String,
    pub shared_by: Option<String>,
    pub sandbox: Option<String>,
    /// The project record it is; none for another person's shared project.
    pub project_id: Option<String>,
}

#[derive(uniffi::Record)]
pub struct KitQueueItem {
    pub id: String,
    pub text: String,
}

#[derive(uniffi::Record)]
pub struct KitQueue {
    pub topic: String,
    pub items: Vec<KitQueueItem>,
    pub sending: Option<String>,
    pub paused: bool,
}

fn items(list: &[wire::QueueItem]) -> Vec<KitQueueItem> {
    list.iter()
        .map(|i| KitQueueItem {
            id: i.id.clone(),
            text: i.text.clone(),
        })
        .collect()
}

/// What the state holds besides chats and messages.
#[derive(uniffi::Record)]
pub struct KitScalars {
    pub epoch: String,
    pub seq: u64,
    pub root_read: u64,
    pub device: Option<String>,
    pub personal_hub: bool,
    pub narration: bool,
    pub narration_rewrite: bool,
    pub transcription: bool,
    pub voice_max_seconds: Option<u32>,
    pub web_push_key: Option<String>,
    pub admin: bool,
    pub awaiting_copies: u32,
}

/// One chat's messages as they changed: gone; or in a new `order`, with the
/// messages that are new or changed in `changed`; or else changed in place
/// (`updated`, at their indexes) and added at the end (`appended`).
/// `changed` holds them packed, in order (`Pack`).
#[derive(uniffi::Record)]
pub struct KitChatChange {
    pub key: String,
    pub gone: bool,
    pub order: Option<Vec<String>>,
    pub changed: Vec<u8>,
    pub updated: Vec<u32>,
    pub appended: u32,
}

/// What a frame asks of the app: `pass` (the event at `index` of an `events`
/// batch, else the frame, carries no chat state: read it), `paired`,
/// `connected`, `resynced`, `sent`, `send_failed`, `incoming`, `alerted`,
/// `get_message`, `unshared`, or `project_files` (read as `pass`).
#[derive(uniffi::Record)]
pub struct KitEffect {
    pub kind: String,
    pub index: Option<u32>,
    pub topic: Option<String>,
    pub id: Option<String>,
    pub client_id: Option<String>,
    pub message: Option<String>,
    /// A `send_failed`'s refusal code, such as `starting`.
    pub reason: Option<String>,
    pub device: Option<String>,
    pub token: Option<String>,
    pub project: Option<String>,
    pub by: Option<String>,
}

fn effect(effect: Effect) -> KitEffect {
    let mut e = KitEffect {
        kind: String::new(),
        index: None,
        topic: None,
        id: None,
        client_id: None,
        message: None,
        reason: None,
        device: None,
        token: None,
        project: None,
        by: None,
    };
    e.kind = match effect {
        Effect::Pass(index) => {
            e.index = index.map(|i| i as u32);
            "pass"
        }
        Effect::ProjectFiles(index) => {
            e.index = index.map(|i| i as u32);
            "project_files"
        }
        Effect::Paired { device, token } => {
            (e.device, e.token) = (Some(device), Some(token));
            "paired"
        }
        Effect::Connected => "connected",
        Effect::Resynced => "resynced",
        Effect::Sent { client_id, id } => {
            (e.client_id, e.id) = (Some(client_id), Some(id));
            "sent"
        }
        Effect::SendFailed {
            client_id,
            message,
            reason,
        } => {
            (e.client_id, e.message, e.reason) = (Some(client_id), Some(message), reason);
            "send_failed"
        }
        Effect::Incoming { topic, id } => {
            (e.topic, e.id) = (topic, Some(id));
            "incoming"
        }
        Effect::Alerted { topic, id } => {
            (e.topic, e.id) = (topic, Some(id));
            "alerted"
        }
        Effect::GetMessage { topic, id } => {
            (e.topic, e.id) = (topic, Some(id));
            "get_message"
        }
        Effect::Older { topic, before } => {
            (e.topic, e.id) = (topic, Some(before));
            "older"
        }
        Effect::Unshared { topic, project, by } => {
            (e.topic, e.project, e.by) = (Some(topic), Some(project), Some(by));
            "unshared"
        }
    }
    .to_owned();
    e
}

/// What a call did: its effects, the scalars, and every changed part.
#[derive(uniffi::Record)]
pub struct KitReport {
    pub effects: Vec<KitEffect>,
    pub scalars: KitScalars,
    pub topics: Vec<KitTopic>,
    pub removed_topics: Vec<String>,
    pub groups: Option<Vec<KitProjectGroup>>,
    pub queues: Option<Vec<KitQueue>>,
    /// Every chat's Progress, as the JSON of `{topic: Progress}`, when it changed.
    pub progress: Option<String>,
    pub dropped: Option<Vec<KitQueue>>,
    pub chats: Vec<KitChatChange>,
}

fn chat_change(state: &chat::State, k: String, change: ChatChange) -> KitChatChange {
    let mut kit = KitChatChange {
        key: String::new(),
        gone: false,
        order: None,
        changed: Vec::new(),
        updated: vec![],
        appended: 0,
    };
    match change.report(state, &k) {
        chat::ChatReport::Gone => kit.gone = true,
        chat::ChatReport::Reordered { order, changed } => {
            kit.order = Some(order.iter().map(|m| m.id.clone()).collect());
            kit.changed = pack(changed);
        }
        chat::ChatReport::InPlace { updated, appended } => {
            kit.updated = updated.iter().map(|(i, _)| *i as u32).collect();
            kit.appended = appended.len() as u32;
            kit.changed = pack(updated.iter().map(|(_, m)| *m).chain(appended));
        }
    }
    kit.key = k;
    kit
}

fn queues(map: &std::collections::BTreeMap<String, wire::Queue>) -> Vec<KitQueue> {
    map.values()
        .map(|q| KitQueue {
            topic: q.topic.clone(),
            items: items(&q.items),
            sending: q.sending.clone(),
            paused: q.paused,
        })
        .collect()
}

fn report(chat: &mut Chat, effects: Vec<Effect>, everything: bool) -> KitReport {
    let mut changes = chat.take_changes();
    let state = &chat.state;
    if everything {
        changes.topics = state.topics.keys().cloned().collect();
        changes.groups = true;
        changes.queues = true;
        changes.progress = true;
        changes.dropped = true;
        changes.messages = state
            .messages
            .keys()
            .map(|k| {
                (
                    k.clone(),
                    ChatChange {
                        reordered: true,
                        updated: state.messages[k].iter().map(|m| m.id.clone()).collect(),
                        ..Default::default()
                    },
                )
            })
            .collect();
    }
    let f = &state.features;
    let (topics, removed_topics) =
        changes
            .topics
            .iter()
            .fold((vec![], vec![]), |(mut set, mut gone), id| {
                match state.topics.get(id) {
                    Some(t) => set.push(topic(t)),
                    None => gone.push(id.clone()),
                }
                (set, gone)
            });
    KitReport {
        effects: effects.into_iter().map(effect).collect(),
        scalars: KitScalars {
            epoch: state.epoch.clone(),
            seq: state.seq,
            root_read: state.root_read,
            device: state.device.clone(),
            personal_hub: f.personal_hub,
            narration: f.narration,
            narration_rewrite: f.narration_rewrite,
            transcription: f.transcription,
            voice_max_seconds: f.voice_max_seconds,
            web_push_key: f.web_push_key.clone(),
            admin: f.admin,
            awaiting_copies: state.awaiting.len() as u32,
        },
        topics,
        removed_topics,
        groups: changes.groups.then(|| {
            state
                .groups
                .values()
                .map(|g| KitProjectGroup {
                    id: g.id.clone(),
                    name: g.name.clone(),
                    shared_by: g.shared_by.clone(),
                    sandbox: some_json(&g.sandbox),
                    project_id: g.project_id.clone(),
                })
                .collect()
        }),
        queues: changes.queues.then(|| queues(&state.queues)),
        progress: changes
            .progress
            .then(|| serde_json::to_string(&state.progress).unwrap_or_default()),
        dropped: changes.dropped.then(|| {
            state
                .dropped
                .iter()
                .map(|(t, list)| KitQueue {
                    topic: t.clone(),
                    items: items(list),
                    sending: None,
                    paused: false,
                })
                .collect()
        }),
        chats: changes
            .messages
            .into_iter()
            .map(|(k, change)| chat_change(state, k, change))
            .collect(),
    }
}

/// Sends that failed for want of a confirmation, and the report.
#[derive(uniffi::Record)]
pub struct KitFailed {
    pub clients: Vec<String>,
    pub report: KitReport,
}

/// A read marker to send, if one advanced, and the report.
#[derive(uniffi::Record)]
pub struct KitMarked {
    pub upto: Option<u64>,
    pub report: KitReport,
}

/// The app's one chat engine.
#[derive(uniffi::Object)]
pub struct ChatEngine {
    chat: Mutex<Chat>,
}

impl ChatEngine {
    fn with<T>(&self, f: impl FnOnce(&mut Chat) -> T) -> T {
        f(&mut self.chat.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

#[uniffi::export]
impl ChatEngine {
    #[uniffi::constructor]
    pub fn new() -> Arc<ChatEngine> {
        Arc::new(ChatEngine {
            chat: Mutex::new(Chat::new()),
        })
    }

    /// Another engine holding the same state, for a copy that goes its own way.
    pub fn copy(&self) -> Arc<ChatEngine> {
        let state = self.with(|chat| chat.state.clone());
        let mut chat = Chat::new();
        chat.state = state;
        Arc::new(ChatEngine {
            chat: Mutex::new(chat),
        })
    }

    /// Applies a frame as the server sent it, in JSON.
    pub fn apply(&self, frame: String) -> KitReport {
        let value: serde_json::Value = serde_json::from_str(&frame).unwrap_or_default();
        self.with(|chat| {
            let effects = chat.apply(&value);
            report(chat, effects, false)
        })
    }

    /// Everything held, as a report of every part: for a copy just loaded.
    pub fn everything(&self) -> KitReport {
        self.with(|chat| report(chat, vec![], true))
    }

    /// A local placeholder for a send: `outgoing` holds a wire message's
    /// sending fields in JSON.
    pub fn add_outgoing(&self, client_id: String, outgoing: String) -> KitReport {
        let value: serde_json::Value = serde_json::from_str(&outgoing).unwrap_or_default();
        self.with(|chat| {
            chat.add_outgoing(&client_id, &value);
            report(chat, vec![], false)
        })
    }

    /// Sends still unconfirmed fail, but for those `keep` names: the ones
    /// the app sends once more when it reconnects.
    pub fn fail_unconfirmed(&self, keep: Vec<String>) -> KitFailed {
        self.with(|chat| {
            let clients = chat.fail_unconfirmed_except(&keep);
            KitFailed {
                clients,
                report: report(chat, vec![], false),
            }
        })
    }

    pub fn remove(&self, topic: Option<String>, ids: Vec<String>) -> KitReport {
        self.with(|chat| {
            chat.remove(topic.as_deref(), &ids);
            report(chat, vec![], false)
        })
    }

    pub fn discard(&self, client_id: String) -> KitReport {
        self.with(|chat| {
            chat.discard(&client_id);
            report(chat, vec![], false)
        })
    }

    pub fn forget_dropped(&self, topic: String) -> KitReport {
        self.with(|chat| {
            chat.forget_dropped(&topic);
            report(chat, vec![], false)
        })
    }

    /// Asks for the chat's messages before the oldest held, as the owner
    /// scrolls up to it: an `older` effect, when the server holds older ones
    /// and none are on their way.
    pub fn load_older(&self, topic: Option<String>) -> KitReport {
        self.with(|chat| {
            let effects = chat
                .load_older(topic.as_deref())
                .map(|before| Effect::Older { topic, before })
                .into_iter()
                .collect();
            report(chat, effects, false)
        })
    }

    /// Whether the server holds older messages of the chat than those held.
    pub fn has_older(&self, topic: Option<String>) -> bool {
        self.with(|chat| chat.has_older(topic.as_deref()))
    }

    /// Whether the chat's older messages are on their way.
    pub fn loading_older(&self, topic: Option<String>) -> bool {
        self.with(|chat| chat.loading_older(topic.as_deref()))
    }

    pub fn mark_read(&self, topic: Option<String>, upto: u64) -> KitReport {
        self.with(|chat| {
            chat.mark_read(topic.as_deref(), upto);
            report(chat, vec![], false)
        })
    }

    pub fn mark_all_read(&self, topic: Option<String>) -> KitMarked {
        self.with(|chat| {
            let upto = chat.mark_all_read(topic.as_deref());
            KitMarked {
                upto,
                report: report(chat, vec![], false),
            }
        })
    }

    /// Everything but the messages, as saved.
    pub fn save_meta(&self) -> String {
        self.with(|chat| chat.save_meta())
    }

    /// One chat's messages, as saved.
    pub fn save_chat(&self, key: String) -> String {
        self.with(|chat| chat.save_chat(&key))
    }

    /// The chats holding messages, by key.
    pub fn chats(&self) -> Vec<String> {
        self.with(|chat| chat.state.messages.keys().cloned().collect())
    }

    pub fn load_meta(&self, json: String) -> bool {
        self.with(|chat| chat.load_meta(&json))
    }

    pub fn load_chat(&self, key: String, json: String) -> bool {
        self.with(|chat| chat.load_chat(&key, &json))
    }

    /// What a chat's row says under its title while its agent is in `state`;
    /// none while the chat holds no messages.
    pub fn row_preview(&self, topic: Option<String>, state: String) -> Option<String> {
        let state = crate::models::AgentState::parse(&state);
        self.with(|chat| chat.row_preview(topic.as_deref(), state))
    }

    /// The prose a message the chat shows reads aloud, by its ID or a
    /// running turn's response's `id~index`.
    pub fn spoken_text(&self, topic: Option<String>, id: String, tool_calls: bool) -> String {
        self.with(|chat| chat.spoken_text(topic.as_deref(), &id, tool_calls))
    }
}

/// How the chat shows its messages, for `ChatEngine::rows`.
#[derive(uniffi::Record)]
pub struct KitRowsOptions {
    pub rows: u32,
    pub show_thinking: bool,
    pub show_tool_calls: bool,
    pub fold_responses: bool,
    pub running: bool,
}

impl From<KitRowsOptions> for rows::RowsOptions {
    fn from(o: KitRowsOptions) -> Self {
        rows::RowsOptions {
            rows: o.rows as usize,
            show_thinking: o.show_thinking,
            show_tool_calls: o.show_tool_calls,
            fold_responses: o.fold_responses,
            running: o.running,
        }
    }
}

/// A row: one shown message, or a folded run of them, by index.
#[derive(uniffi::Record)]
pub struct KitRow {
    pub folded: bool,
    pub id: String,
    pub messages: Vec<u32>,
}

/// A question thread; its messages packed.
#[derive(uniffi::Record)]
pub struct KitQuestionThread {
    pub id: String,
    pub menus: Vec<u8>,
    pub replies: Vec<u8>,
    /// `answered`, `cancelled`, or `resolved`.
    pub ending: String,
    pub receipt: Option<Vec<u8>>,
}

/// What a chat draws (`rows::ChatRows`); messages packed.
#[derive(uniffi::Record)]
pub struct KitChatRows {
    pub start: u32,
    pub earlier: bool,
    pub shown: Vec<u8>,
    pub rows: Vec<KitRow>,
    pub status: Option<Vec<u8>>,
    pub threads: Vec<KitQuestionThread>,
    pub interrupted: Vec<String>,
    pub working: Option<u32>,
}

fn kit_rows(drawn: rows::ChatRows) -> KitChatRows {
    KitChatRows {
        start: drawn.start as u32,
        earlier: drawn.earlier,
        shown: pack(&drawn.shown),
        rows: drawn
            .rows
            .into_iter()
            .map(|r| KitRow {
                folded: r.folded,
                id: r.id,
                messages: r.messages.into_iter().map(|i| i as u32).collect(),
            })
            .collect(),
        status: drawn.status.as_ref().map(|m| pack([m])),
        threads: drawn
            .threads
            .iter()
            .map(|t| KitQuestionThread {
                id: t.id.clone(),
                menus: pack(t.menus()),
                replies: pack(t.replies()),
                ending: name(&t.ending),
                receipt: t.receipt.as_ref().map(|m| pack([m])),
            })
            .collect(),
        interrupted: drawn.interrupted,
        working: drawn.working.map(|i| i as u32),
    }
}

#[uniffi::export]
impl ChatEngine {
    /// What a chat draws of its messages: the window of its newest
    /// `options.rows` rows, as `rows::chat_rows` works it out.
    pub fn rows(&self, topic: Option<String>, options: KitRowsOptions) -> KitChatRows {
        let options = options.into();
        self.with(|chat| {
            kit_rows(rows::chat_rows(
                chat.list(&chat::key(topic.as_deref())),
                &options,
            ))
        })
    }

    /// How many rows a chat's messages from `from` on draw.
    pub fn row_count(&self, topic: Option<String>, from: u32, options: KitRowsOptions) -> u32 {
        let options = options.into();
        self.with(|chat| {
            rows::row_count(
                chat.list(&chat::key(topic.as_deref())),
                from as usize,
                &options,
            ) as u32
        })
    }
}

fn named<T: serde::de::DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::from(text)).ok()
}

fn parsed<T: serde::de::DeserializeOwned>(text: &Option<String>) -> Option<T> {
    text.as_deref().and_then(|t| serde_json::from_str(t).ok())
}

fn pairs(flat: &[u32]) -> Vec<[u32; 2]> {
    flat.chunks(2)
        .filter(|p| p.len() == 2)
        .map(|p| [p[0], p[1]])
        .collect()
}

fn wire_blob(b: KitBlob) -> wire::BlobRef {
    wire::BlobRef {
        id: b.id,
        mime: b.mime,
        size: b.size,
        width: b.width,
        height: b.height,
        file_name: b.file_name,
        duration: b.duration,
        duration_ms: b.duration_ms,
        frame_rate: b.frame_rate,
        subtitles: b
            .subtitles
            .into_iter()
            .filter_map(|t| {
                Some(wire::Subtitle {
                    role: named(&t.role)?,
                    id: t.id,
                    file_name: t.file_name,
                    label: t.label,
                    language: t.language,
                    cues: t.cues,
                })
            })
            .collect(),
    }
}

/// A message an app made, as the engine holds it; none when its kind,
/// sender, or format is not one the kit knows.
fn from_kit(m: KitMessage) -> Option<Message> {
    Some(Message {
        from: named(&m.from)?,
        kind: named(&m.kind)?,
        format: named(&m.format)?,
        bold: pairs(&m.bold),
        buttons: m
            .buttons
            .into_iter()
            .map(|row| {
                row.into_iter()
                    .map(|c| crate::models::Choice {
                        text: c.text,
                        data: c.data,
                        role: c.role.as_deref().and_then(named),
                    })
                    .collect()
            })
            .collect(),
        blobs: m.blobs.into_iter().map(wire_blob).collect(),
        quiet: m.quiet,
        delivery: m.delivery.as_deref().and_then(named),
        receipt: m.receipt.as_deref().and_then(named),
        cancellable: m.cancellable,
        refusal: m.refusal.as_deref().and_then(named),
        progress: parsed(&m.progress),
        progress_update: parsed(&m.progress_update),
        progress_item: parsed(&m.progress_item),
        question: parsed(&m.question),
        answered: parsed(&m.answered),
        approval: parsed(&m.approval),
        secret: parsed(&m.secret),
        alert: m.alert.as_deref().and_then(named),
        timer: m.timer.and_then(|t| {
            Some(wire::Timer {
                state: named(&t.state)?,
                id: t.id,
                ends_ms: t.ends_ms,
            })
        }),
        refs: parsed(&m.refs),
        origin: parsed(&m.origin),
        marks: parsed(&m.marks),
        marked: m
            .marked
            .map(|list| list.into_iter().map(wire_blob).collect()),
        spoken: parsed(&m.spoken),
        page_marks: parsed(&m.page_marks),
        mentions: parsed(&m.mentions),
        note: parsed(&m.note),
        id: m.id,
        topic: m.topic,
        ts: m.ts,
        text: m.text,
        reply_prompt: m.reply_prompt,
        reply_to: m.reply_to,
        client_id: m.client_id,
        edited: m.edited,
        error: m.error,
        reason: m.reason,
        history: m.history,
        transcript: m.transcript,
        interrupted: m.interrupted,
        responses: m.responses,
        thinking: m.thinking,
        is_thinking: false,
        links: m.links,
        same: m.same,
        step: false,
        page: m.page,
        anchor: m.anchor,
        rev: m.rev,
    })
}

#[uniffi::export]
impl ChatEngine {
    /// Inserts or replaces messages an app made, as frames' messages are.
    pub fn upsert(&self, messages: Vec<KitMessage>) -> KitReport {
        let messages: Vec<Message> = messages.into_iter().filter_map(from_kit).collect();
        self.with(|chat| {
            chat.upsert_all(messages);
            report(chat, vec![], false)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message's page marks reach the app in the pack, as their JSON, after `spoken`.
    #[test]
    fn page_marks_travel_in_the_pack() {
        let engine = ChatEngine::new();
        let frame = json(
            &serde_json::json!({"type": "message", "seq": 1, "message": {
            "id": "1793959200123", "topic": "42", "from": "owner", "ts": 1, "kind": "text", "text": "A few things.",
            "format": "plain", "page_marks": [
                {"number": 1, "plugin": "diff", "page": "change-c7f3a", "item": "change c7f3a · src/auth.rs",
                 "where": "new 42 to new 44", "note": "Read this from the config"},
                {"number": 2, "plugin": "diff", "page": "change-c7f3a", "item": "change c7f3a · src/auth.rs",
                 "note": "Split this file"}]}}),
        );
        let report = engine.apply(frame);
        let packed: Vec<u8> = report
            .chats
            .iter()
            .flat_map(|c| c.changed.clone())
            .collect();
        let text = String::from_utf8_lossy(&packed);
        let start = text
            .find("[{\"number\":1,\"plugin\"")
            .expect("page marks packed");
        let shown: Vec<wire::PageMarkShown> =
            serde_json::from_str(&text[start..start + text[start..].find("}]").unwrap() + 2])
                .unwrap();
        assert_eq!(shown.len(), 2);
        assert_eq!(shown[0].r#where.as_deref(), Some("new 42 to new 44"));
        assert_eq!(shown[1].r#where, None);
        // And back from the app, as an upsert carries them.
        let back: Option<Vec<wire::PageMarkShown>> = parsed(&Some(json(&shown)));
        assert_eq!(back.as_deref(), Some(&shown[..]));
    }
}
