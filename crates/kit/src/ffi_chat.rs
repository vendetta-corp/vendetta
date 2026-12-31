//! The chat engine for the iOS kit, through UniFFI: one `ChatEngine` the app
//! owns, and after each call a `KitReport` of what changed, with the changed
//! chats, messages, and topics as records. Parts of a message few carry
//! (a Progress card, a question, marks) travel as wire JSON, decoded only for those.
use crate::chat::{self, Chat, ChatChange, Effect};
use crate::ffi_chat_view::KitDeletionNote;
use crate::ffi_log::{KitLogBook, KitLogName, KitLogSpan};
use crate::group::{self, GroupView, Invites, Joins};
use crate::log_view::LogLine;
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
    /// A manager's unflagged reply to a team update while its updates are quiet.
    pub routine: bool,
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
    pub always: Option<String>,
    pub deny_words: bool,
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
/// `marks`, `spoken`, `page_marks`, `mentions`, `note`, and `in_group` as their JSON, then
/// `edits` (JSON, a list of `LiveEdit`), `edits_link`, and `parts` (JSON, a list of `Part`). After `rev`, what the kit works
/// out of it: `is_own`, `offers_send_again`, `resend_text`, `is_status`,
/// `may_be_spoken`, `is_thinking` and `step` (a shown response's), `is_blank`, and of one drawn
/// from the message log `row` and `unlogged`.
/// VendettaKit's `Pack` reads it.
pub(crate) struct Pack(pub(crate) Vec<u8>);

impl Pack {
    pub(crate) fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    pub(crate) fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f64(&mut self, v: f64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub(crate) fn bool(&mut self, v: bool) {
        self.u8(v as u8);
    }
    pub(crate) fn str(&mut self, v: &str) {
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
    pub(crate) fn ostr(&mut self, v: Option<&str>) {
        self.opt(v, |p, v| p.str(v));
    }
    fn ou32(&mut self, v: Option<u32>) {
        self.opt(v, |p, v| p.u32(v));
    }
    pub(crate) fn list<T>(&mut self, items: &[T], mut f: impl FnMut(&mut Self, &T)) {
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
        self.bool(m.routine);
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
        self.json(m.always.as_ref());
        self.bool(m.deny_words);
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
        self.json(m.in_group.as_ref());
        self.json((!m.edits.is_empty()).then_some(&m.edits));
        self.ostr(m.edits_link.as_deref());
        self.json((!m.parts.is_empty()).then_some(&m.parts));
        self.0.extend_from_slice(&m.rev.to_le_bytes());
        // What the kit works out of it.
        self.bool(m.is_own());
        self.bool(m.offers_send_again());
        self.ostr(m.resend_text().as_deref());
        self.bool(m.is_status());
        self.bool(m.may_be_spoken());
        self.bool(m.is_thinking);
        self.bool(m.step);
        self.bool(m.is_blank());
        self.ostr(m.row.as_deref());
        self.bool(m.unlogged);
        self.bool(m.writing);
        self.u32(m.writing_settled);
        self.bool(m.writing_done);
    }
}

pub(crate) fn pack<'a>(messages: impl IntoIterator<Item = &'a Message>) -> Vec<u8> {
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
    /// What lists count it as (`Topic::counted`).
    pub counted: String,
    pub group: Option<String>,
    /// Of a chat of several agents, the wire `TopicGroup` as JSON.
    pub group_chat: Option<String>,
    pub master: bool,
    pub manager: bool,
    /// A manager's replies to team updates alert the owner; none on any other chat.
    pub team_updates: Option<bool>,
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
    /// The wire `TopicMember`, as JSON: whom its team waits for or works through.
    pub team_member: Option<String>,
    pub pins: Vec<KitPin>,
    pub muted: bool,
    pub kept: bool,
    pub ephemeral: bool,
    pub reload_pending: bool,
    pub stale_ms: Option<i64>,
    pub limit_resets_ms: Option<i64>,
    pub background_jobs: Option<u32>,
    pub background_since_ms: Option<i64>,
    pub running_jobs: u32,
    pub turn_started_ms: Option<i64>,
    pub permission_mode: Option<String>,
    pub headless: bool,
    pub choice_ms: Option<i64>,
    pub compacting_ms: Option<i64>,
    pub stopping_ms: Option<i64>,
    /// `wire::StaleBuild` as JSON, while its agent runs an older build.
    pub stale_build: Option<String>,
    /// What it says of its deletion that waits for its computer.
    pub deletion: Option<KitDeletionNote>,
    /// "loading" until the server knows whether its messages are saved, "unsaved" where they are not
    /// yet, "away" where its computer is and can't say, "missing" when they are found nowhere, "unreadable" when its computer's log is, "unconnected" when the chat has no agent.
    pub lacks: Option<String>,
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
    /// Its conversation as every server of the fleet names it, by which its messages find it again.
    pub fleet_key: Option<String>,
    pub provider: Option<String>,
    /// While snoozed: when it comes back.
    pub snoozed_until_ms: Option<i64>,
    /// The wire `Settled`, as JSON, while settled.
    pub settled: Option<String>,
    /// The wire `TopicGit`, as JSON, where the worker knows it.
    pub git: Option<String>,
    /// The chat in the message log it is drawn from.
    pub log: Option<KitLogName>,
    /// When it was last active (`Chat::active`).
    pub active: Option<i64>,
    /// What its menus read of it, as the kit reads it (`chat_menu::Chat::of`).
    pub menu: crate::ffi_chat_view::KitMenuChat,
}

fn topic(chat: &Chat, t: &Topic) -> KitTopic {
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
        counted: t.counted().name().to_owned(),
        group: t.group.clone(),
        group_chat: some_json(&t.group_chat),
        master: t.master,
        manager: t.manager,
        team_updates: t.team_updates,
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
        ephemeral: t.ephemeral,
        reload_pending: t.reload_pending,
        stale_ms: t.stale_ms,
        limit_resets_ms: t.limit_resets_ms,
        background_jobs: t.background_jobs,
        background_since_ms: t.background_since_ms,
        running_jobs: t.running_jobs,
        turn_started_ms: t.turn_started_ms,
        permission_mode: t.permission_mode.clone(),
        headless: t.headless,
        choice_ms: t.choice_ms,
        compacting_ms: t.compacting_ms,
        stopping_ms: t.stopping_ms,
        stale_build: some_json(&t.stale_build),
        deletion: t.deletion_note().map(Into::into),
        lacks: t.lacks.map(|lacks| match lacks {
            wire::TopicLacks::Loading => "loading".to_owned(),
            wire::TopicLacks::Unsaved => "unsaved".to_owned(),
            wire::TopicLacks::Away => "away".to_owned(),
            wire::TopicLacks::Missing => "missing".to_owned(),
            wire::TopicLacks::Unreadable => "unreadable".to_owned(),
            wire::TopicLacks::Unconnected => "unconnected".to_owned(),
        }),
        ended: t.ended.clone(),
        deletes_ms: t.deletes_ms,
        subagents: (!t.subagents.is_empty()).then(|| json(&t.subagents)),
        team_member: some_json(&t.team_member),
        sandbox: some_json(&t.sandbox),
        worker: some_json(&t.worker),
        checkout: some_json(&t.checkout),
        declared: some_json(&t.declared),
        shared: some_json(&t.shared),
        shares: (!t.shares.is_empty()).then(|| json(&t.shares)),
        start: some_json(&t.start),
        conversation: t.conversation.clone(),
        fleet_key: t.fleet_key.clone(),
        provider: t.provider.clone(),
        snoozed_until_ms: t.snoozed_until_ms,
        settled: some_json(&t.settled),
        git: some_json(&t.git),
        log: t.log.as_ref().map(|log| KitLogName {
            worker: log.worker.clone(),
            chat: log.chat.clone(),
        }),
        active: chat.active(&t.id),
        menu: crate::chat_menu::Chat::of(t).into(),
    }
}

#[derive(uniffi::Record)]
pub struct KitProjectGroup {
    pub id: String,
    pub name: String,
    pub shared_by: Option<String>,
    /// Whether a shared project's sharer answers: `linked` or `unreachable`.
    pub shared_state: Option<String>,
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
    pub narration_away: Option<String>,
    pub narration_rewrite: bool,
    pub transcription: bool,
    pub transcription_away: Option<String>,
    pub voice_max_seconds: Option<u32>,
    pub web_push_key: Option<String>,
    pub admin: bool,
    pub restart_headless: bool,
    pub restart_login: bool,
    /// Chats of several agents can be made.
    pub group_chats: bool,
    pub awaiting_copies: u32,
}

/// One chat's messages as they changed: gone; or in a new `order`, with the
/// messages that are new or changed in `changed`; or else changed in place
/// (`updated`, at their indexes) and added at the end (`appended`).
/// `changed` holds them packed, in order (`Pack`); `active` is when the chat was
/// last active (`Chat::active`).
#[derive(uniffi::Record)]
pub struct KitChatChange {
    pub key: String,
    pub gone: bool,
    pub order: Option<Vec<String>>,
    pub changed: Vec<u8>,
    pub updated: Vec<u32>,
    pub appended: u32,
    pub active: Option<i64>,
}

/// What a frame asks of the app: `pass` (the event at `index` of an `events`
/// batch, else the frame, carries no chat state: read it), `paired`,
/// `connected`, `resynced`, `sent`, `send_failed`, `send_again`, `incoming`, `alerted`,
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
    /// A `rejected`'s code.
    pub code: Option<String>,
    /// A `toast`'s text.
    pub text: Option<String>,
    pub warning: bool,
    /// A `blob`'s or `narration_part`'s type and base64 data.
    pub mime: Option<String>,
    pub data: Option<String>,
    pub file_name: Option<String>,
    /// A `result`'s, `request_failed`'s, or `narration_part`'s request.
    pub request: Option<String>,
    pub ok: bool,
    pub uncertain: bool,
    pub busy: bool,
    /// A `result`'s value, as JSON.
    pub value: Option<String>,
    /// A `narration_part`'s place, and the whole reading's estimated seconds.
    pub part: Option<u32>,
    pub length: Option<f64>,
    /// How long a `send_again`'s chat rests before what waits in it goes.
    pub after_ms: Option<u32>,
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
        code: None,
        text: None,
        warning: false,
        mime: None,
        data: None,
        file_name: None,
        request: None,
        ok: false,
        uncertain: false,
        busy: false,
        value: None,
        part: None,
        length: None,
        after_ms: None,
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
        Effect::SendFailed { client_id, message } => {
            (e.client_id, e.message) = (Some(client_id), Some(message));
            "send_failed"
        }
        Effect::SendAgain { topic, after_ms } => {
            (e.topic, e.after_ms) = (Some(topic), Some(after_ms));
            "send_again"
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
        Effect::Tasks(index) => {
            e.index = index.map(|i| i as u32);
            "tasks"
        }
        Effect::Rejected { code, message } => {
            (e.code, e.message) = (Some(code), Some(message));
            "rejected"
        }
        Effect::Toast { text, warning } => {
            (e.text, e.warning) = (Some(text), warning);
            "toast"
        }
        Effect::Blob {
            id,
            mime,
            data,
            file_name,
        } => {
            (e.id, e.mime, e.data, e.file_name) = (Some(id), Some(mime), Some(data), file_name);
            "blob"
        }
        Effect::RequestFailed { request, message } => {
            (e.request, e.message) = (Some(request), Some(message));
            "request_failed"
        }
        Effect::Result(r) => {
            (e.request, e.ok, e.message, e.uncertain, e.busy, e.reason) = (
                Some(r.request),
                r.ok,
                r.message,
                r.uncertain,
                r.busy,
                r.reason,
            );
            e.value = Some(json(&r.value));
            "result"
        }
        Effect::NarrationPart {
            request,
            index,
            mime,
            data,
            length,
        } => {
            (e.request, e.part, e.mime, e.data, e.length) =
                (Some(request), Some(index), Some(mime), Some(data), length);
            "narration_part"
        }
        Effect::PushRegistered => "push_registered",
        Effect::WebPushRegistered => "web_push_registered",
        Effect::WebPushUnregistered => "web_push_unregistered",
        Effect::Projects => "projects",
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
    /// The chat list in the server's order, when it changed.
    pub list: Option<KitChatList>,
    /// The owner's pins, when they changed.
    pub pinned: Option<KitPinned>,
    /// The owner's messages whose chat the server doesn't list, when they changed (`Chat::unplaced`).
    pub unplaced: Option<Vec<KitUnplaced>>,
    pub chats: Vec<KitChatChange>,
}

/// A message of the owner's whose chat the server doesn't list (`chat::Unplaced`).
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct KitUnplaced {
    /// Its chat's title.
    pub chat: String,
    /// It alone, packed as `KitChatChange::changed` is.
    pub message: Vec<u8>,
}

/// The chat list in the server's order (docs/app-protocol.md, Chat list).
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct KitChatList {
    /// The Master's chat, above every section.
    pub master: Option<String>,
    pub sections: Vec<KitListSection>,
}

/// One project's chats in the list.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct KitListSection {
    /// The group's ID, else as docs/app-protocol.md, Chat list, names it.
    pub id: String,
    pub title: String,
    pub rows: Vec<KitListRow>,
}

/// One row: a chat by topic ID, and where it sits.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct KitListRow {
    pub topic: String,
    pub depth: u32,
    pub band: crate::tree::KitBand,
    pub managed_by: Option<String>,
    pub elsewhere: bool,
}

impl From<&wire::ChatList> for KitChatList {
    fn from(list: &wire::ChatList) -> Self {
        KitChatList {
            master: list.master.clone(),
            sections: list
                .sections
                .iter()
                .map(|section| KitListSection {
                    id: section.id.clone(),
                    title: section.title.clone(),
                    rows: section
                        .rows
                        .iter()
                        .map(|row| KitListRow {
                            topic: row.topic.clone(),
                            depth: row.depth,
                            band: match row.band {
                                wire::ListBand::Pinned => crate::tree::KitBand::Pinned,
                                wire::ListBand::Declared => crate::tree::KitBand::Declared,
                                wire::ListBand::Live => crate::tree::KitBand::Live,
                                wire::ListBand::Exited => crate::tree::KitBand::Exited,
                            },
                            managed_by: row.managed_by.clone(),
                            elsewhere: row.elsewhere,
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

impl From<&KitChatList> for wire::ChatList {
    fn from(list: &KitChatList) -> Self {
        wire::ChatList {
            master: list.master.clone(),
            sections: list
                .sections
                .iter()
                .map(|section| wire::ListSection {
                    id: section.id.clone(),
                    title: section.title.clone(),
                    rows: section
                        .rows
                        .iter()
                        .map(|row| wire::ListRow {
                            topic: row.topic.clone(),
                            depth: row.depth,
                            band: match row.band {
                                crate::tree::KitBand::Pinned => wire::ListBand::Pinned,
                                crate::tree::KitBand::Declared => wire::ListBand::Declared,
                                crate::tree::KitBand::Live => wire::ListBand::Live,
                                crate::tree::KitBand::Exited => wire::ListBand::Exited,
                            },
                            managed_by: row.managed_by.clone(),
                            elsewhere: row.elsewhere,
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

use crate::tree::KitBand;

/// The band a row sorts in, list-order's, as the bindings name it.
#[uniffi::remote(Enum)]
pub enum KitBand {
    Pinned,
    Declared,
    Live,
    Exited,
}

/// What Mark as read covers of `chats` and the sections `projects` names by ID.
#[uniffi::export]
pub fn list_read_covers(
    list: KitChatList,
    chats: Vec<String>,
    projects: Vec<String>,
) -> Vec<String> {
    let chats: Vec<&str> = chats.iter().map(String::as_str).collect();
    let projects: Vec<&str> = projects.iter().map(String::as_str).collect();
    crate::chat_list::read_covers(&wire::ChatList::from(&list), &chats, &projects)
}

/// A row as a reorder reads it, for [`list_siblings`]: its depth and band,
/// none counting as one with each other.
#[derive(uniffi::Record)]
pub struct KitSiblingRow {
    pub depth: u32,
    pub band: Option<crate::tree::KitBand>,
}

/// The rows a reorder may move the row at `at` among, by index, itself
/// included: of its depth beneath the same row, in its band.
#[uniffi::export]
pub fn list_siblings(rows: Vec<KitSiblingRow>, at: u32) -> Vec<u32> {
    let rows: Vec<(u32, Option<crate::tree::KitBand>)> =
        rows.iter().map(|row| (row.depth, row.band)).collect();
    crate::chat_list::siblings(&rows, at as usize)
        .into_iter()
        .map(|i| i as u32)
        .collect()
}

/// The list as a reorder shows it before the server's comes back: `topics`,
/// siblings in the order asked, with their teams, in their blocks' places.
#[uniffi::export]
pub fn list_moved(list: KitChatList, topics: Vec<String>) -> KitChatList {
    let topics: Vec<&str> = topics.iter().map(String::as_str).collect();
    KitChatList::from(&crate::chat_list::moved(
        &wire::ChatList::from(&list),
        &topics,
    ))
}

/// What Mark all as read covers: the Master, every row, then `everyone` else.
#[uniffi::export]
pub fn list_read_all(list: KitChatList, everyone: Vec<String>) -> Vec<String> {
    let everyone: Vec<&str> = everyone.iter().map(String::as_str).collect();
    crate::chat_list::read_all(&wire::ChatList::from(&list), &everyone)
}

/// The owner's pins (docs/app-protocol.md, `pinned`).
#[derive(uniffi::Record)]
pub struct KitPinned {
    /// Topic IDs, in the order pinned.
    pub agents: Vec<String>,
    /// Project names, in pin order.
    pub projects: Vec<String>,
}

fn chat_change(chat: &Chat, k: String, change: ChatChange) -> KitChatChange {
    let state = &chat.state;
    let mut kit = KitChatChange {
        key: String::new(),
        gone: false,
        order: None,
        changed: Vec::new(),
        updated: vec![],
        appended: 0,
        active: chat.active(&k),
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
    let chat = &*chat;
    let state = &chat.state;
    if everything {
        changes.topics = state.topics.keys().cloned().collect();
        changes.groups = true;
        changes.queues = true;
        changes.progress = true;
        changes.list = true;
        changes.pinned = true;
        changes.unplaced = true;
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
                    Some(t) => set.push(topic(chat, t)),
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
            narration_away: f.narration_away.clone(),
            narration_rewrite: f.narration_rewrite,
            transcription: f.transcription,
            transcription_away: f.transcription_away.clone(),
            voice_max_seconds: f.voice_max_seconds,
            web_push_key: f.web_push_key.clone(),
            admin: f.admin,
            restart_headless: f.restart_headless,
            restart_login: f.restart_login,
            group_chats: f.groups,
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
                    shared_state: g.shared_state.map(|state| {
                        match state {
                            vendetta_app_wire::PeerState::Linked => "linked",
                            vendetta_app_wire::PeerState::Unreachable => "unreachable",
                        }
                        .to_owned()
                    }),
                    sandbox: some_json(&g.sandbox),
                    project_id: g.project_id.clone(),
                })
                .collect()
        }),
        queues: changes.queues.then(|| queues(&state.queues)),
        progress: changes
            .progress
            .then(|| serde_json::to_string(&state.progress).unwrap_or_default()),
        list: changes.list.then(|| KitChatList::from(&state.list)),
        pinned: changes.pinned.then(|| KitPinned {
            agents: state.pinned.agents.clone(),
            projects: state.pinned.projects.clone(),
        }),
        unplaced: changes.unplaced.then(|| {
            let unplaced = chat.unplaced().into_iter();
            unplaced
                .map(|u| KitUnplaced {
                    chat: u.chat,
                    message: pack([&u.message]),
                })
                .collect()
        }),
        chats: changes
            .messages
            .into_iter()
            .map(|(k, change)| chat_change(chat, k, change))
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
    /// Of a chat of the message log: the place of the newest row read, and the chat it is of.
    pub n: Option<u64>,
    pub log_chat: Option<String>,
    pub report: KitReport,
}

/// A send that waits on this device, to write now (`Chat::held`).
#[derive(uniffi::Record)]
pub struct KitHeld {
    pub client_id: String,
    pub topic: Option<String>,
    /// Its `send` in JSON, but for its attachments.
    pub frame: String,
}

/// The app's one chat engine.
#[derive(uniffi::Object)]
pub struct ChatEngine {
    chat: Mutex<Chat>,
}

impl ChatEngine {
    pub(crate) fn with<T>(&self, f: impl FnOnce(&mut Chat) -> T) -> T {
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
        Arc::new(ChatEngine {
            chat: Mutex::new(self.with(|chat| chat.copied())),
        })
    }

    /// Applies a frame as the server sent it, in JSON.
    pub fn apply(&self, frame: String) -> KitReport {
        let value: serde_json::Value = serde_json::from_str(&frame).unwrap_or_default();
        self.with(|chat| {
            let effects = crate::passed::expand(chat.apply(&value), &value);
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

    /// Notes that a send is written to the server (`Chat::went_to`).
    pub fn went_to(&self, client_id: String, now_ms: i64) -> KitReport {
        self.with(|chat| {
            chat.went_to(&client_id, now_ms);
            report(chat, vec![], false)
        })
    }

    /// Keeps the `send`, in JSON, of a message just put in its chat (`Chat::keep_send`).
    pub fn keep_send(&self, client_id: String, frame: String) -> KitReport {
        let frame: serde_json::Value = serde_json::from_str(&frame).unwrap_or_default();
        self.with(|chat| {
            chat.keep_send(&client_id, &frame);
            report(chat, vec![], false)
        })
    }

    /// Has a message wait for its server, if it was never written (`Chat::hold`).
    pub fn hold(&self, client_id: String) -> KitReport {
        self.with(|chat| {
            chat.hold(&client_id);
            report(chat, vec![], false)
        })
    }

    /// Has a message wait behind earlier ones that wait (`Chat::hold_behind`).
    pub fn hold_behind(&self, client_id: String) -> KitReport {
        self.with(|chat| {
            chat.hold_behind(&client_id);
            report(chat, vec![], false)
        })
    }

    /// Has a waiting message say it waits for an earlier one (`Chat::hold_next`).
    pub fn hold_next(&self, client_id: String) -> KitReport {
        self.with(|chat| {
            chat.hold_next(&client_id);
            report(chat, vec![], false)
        })
    }

    /// A message that waited goes now, or fails: this device then keeps it no longer (`Chat::go`).
    pub fn go(&self, client_id: String, now_ms: i64) -> KitReport {
        self.with(|chat| {
            chat.go(&client_id, now_ms);
            report(chat, vec![], false)
        })
    }

    /// Whether this device still keeps a message (`Chat::keeps`).
    pub fn keeps(&self, client_id: String) -> bool {
        self.with(|chat| chat.keeps(&client_id))
    }

    /// How long ago a message was first written, for its `send` (`Chat::ago`).
    pub fn ago(&self, client_id: String, now_ms: i64) -> Option<i64> {
        self.with(|chat| chat.ago(&client_id, now_ms))
    }

    /// Whether Send again sends a message as a new one (`Chat::goes_anew`).
    pub fn goes_anew(&self, client_id: String) -> bool {
        self.with(|chat| chat.goes_anew(&client_id))
    }

    /// The owner sends a failed message again, as `new_id` where it goes anew; it still shows failed
    /// when too little is kept (`Chat::again`).
    pub fn again(&self, client_id: String, new_id: String, now_ms: i64) -> KitReport {
        self.with(|chat| {
            chat.again(&client_id, &new_id, now_ms);
            report(chat, vec![], false)
        })
    }

    /// The messages that wait here for their server, in the order written (`Chat::held`).
    pub fn held(&self) -> Vec<KitHeld> {
        let held = self.with(|chat| chat.held());
        held.into_iter()
            .map(|h| KitHeld {
                client_id: h.client_id,
                topic: h.topic,
                frame: h.frame.to_string(),
            })
            .collect()
    }

    /// Whether a message waits here for its server (`Message::is_held`).
    pub fn is_held(&self, client_id: String) -> bool {
        self.with(|chat| chat.find_send(&client_id).is_some_and(|m| m.is_held()))
    }

    /// Puts a message no chat shows in the chat the owner picked, as `new_id` (`Chat::place`).
    pub fn place(&self, client_id: String, topic: String, new_id: String) -> KitReport {
        self.with(|chat| {
            chat.place(&client_id, &topic, &new_id);
            report(chat, vec![], false)
        })
    }

    /// Fails a send that did not leave this device (`Chat::fail_local`).
    pub fn fail_local(&self, client_id: String, why: String) -> KitReport {
        self.with(|chat| {
            chat.fail_local(&client_id, &why);
            report(chat, vec![], false)
        })
    }

    /// Whether Send again may run a send twice (`Message::may_run_twice`).
    pub fn may_run_twice(&self, client_id: String) -> bool {
        self.with(|chat| {
            chat.find_local(&client_id)
                .is_some_and(|m| m.may_run_twice())
        })
    }

    /// Whether a send went to another server (`Message::went_elsewhere`).
    pub fn went_elsewhere(&self, client_id: String) -> bool {
        self.with(|chat| {
            chat.find_local(&client_id)
                .is_some_and(|m| m.went_elsewhere())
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

    pub fn discard(&self, client_id: String) -> KitReport {
        self.with(|chat| {
            chat.discard(&client_id);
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

    /// Marks a chat read to its newest message, and one of the message log to its newest row drawn,
    /// or with `all` to its newest.
    pub fn mark_all_read(&self, topic: Option<String>, all: bool) -> KitMarked {
        self.with(|chat| {
            let (upto, rows) = chat.mark_shown_read(topic.as_deref(), all);
            let (n, log_chat) = rows.unzip();
            KitMarked {
                upto,
                n,
                log_chat,
                report: report(chat, vec![], false),
            }
        })
    }

    /// Everything but the messages, as saved.
    pub fn save_meta(&self, epoch: String, seq: u64) -> String {
        let state = self.with(|chat| chat.meta_at(epoch, seq));
        serde_json::to_string(&state).unwrap_or_default()
    }

    /// One chat's messages, as saved.
    pub fn save_chat(&self, key: String) -> String {
        self.with(|chat| chat.save_chat(&key))
    }

    /// One of the owner's messages, as saved the moment it changes (`Chat::save_send`).
    pub fn save_send(&self, client_id: String) -> Option<String> {
        self.with(|chat| chat.save_send(&client_id))
    }

    /// Takes what `save_send` gave, after the chats are loaded (`Chat::load_send`).
    pub fn load_send(&self, client_id: String, json: Option<String>) -> KitReport {
        self.with(|chat| {
            chat.load_send(&client_id, json.as_deref());
            report(chat, vec![], false)
        })
    }

    /// The chats holding messages, by key.
    pub fn chats(&self) -> Vec<String> {
        self.with(|chat| chat.state.messages.keys().cloned().collect())
    }

    pub fn load_meta(&self, json: String) -> bool {
        self.with(|chat| chat.load_meta(&json))
    }

    pub fn load_chat(&self, key: String, json: String) -> bool {
        // Read before the lock is taken, so chats are read side by side.
        let saved = serde_json::from_str(&json).ok();
        self.with(|chat| chat.take_saved(&key, saved))
    }

    /// What a chat's row says under its title while its agent is in `state`;
    /// none while the chat holds no messages.
    pub fn row_preview(&self, topic: Option<String>, state: String) -> Option<String> {
        let state = crate::models::AgentState::parse(&state);
        self.with(|chat| chat.row_preview(topic.as_deref(), state))
    }

    /// What a chat waits on the owner for while its agent is in `state`; none in a state
    /// that asks nothing.
    pub fn asking(&self, topic: Option<String>, state: String) -> Option<crate::chat::Asking> {
        let state = crate::models::AgentState::parse(&state);
        self.with(|chat| chat.asking(topic.as_deref(), state))
    }

    /// The cards above a chat's composer for messages sent while its agent works,
    /// as JSON (`queued::Queued`).
    pub fn queued(&self, topic: Option<String>, running: bool, delivers_now: bool) -> String {
        self.with(|chat| {
            serde_json::to_string(&chat.queued(topic.as_deref(), running, delivers_now))
                .unwrap_or_default()
        })
    }

    /// A chat's pinned plan as one bar, as JSON (`plan_bar::PlanBar`); none without a plan.
    pub fn plan_bar(&self, topic: Option<String>) -> Option<String> {
        self.with(|chat| serde_json::to_string(&chat.plan_bar(topic.as_deref())?).ok())
    }

    /// A group's chat as it stands now (`group::view`); none for another chat.
    pub fn group_view(&self, topic: &str, now_ms: i64) -> Option<GroupView> {
        self.with(|chat| Some(group::view(chat.group_of(Some(topic))?, now_ms)))
    }

    /// Whether `text`, a reply to the message `reply` or to none, asks no one of the group
    /// (`group::asks_nobody`); never of another chat.
    pub fn group_asks_nobody(&self, topic: &str, text: &str, reply: Option<String>) -> bool {
        self.with(|chat| {
            let replied = reply.and_then(|id| chat.shown(Some(topic), &id));
            chat.group_of(Some(topic))
                .is_some_and(|group| group::asks_nobody(group, text, replied.as_ref()))
        })
    }

    /// The places of those of `titles` that a group's `@` leaves out (`group::read_as_members`);
    /// none of another chat's.
    pub fn group_read_as_members(&self, topic: &str, titles: Vec<String>) -> Vec<u32> {
        self.with(|chat| {
            let group = chat.group_of(Some(topic));
            group.map_or_else(Vec::new, |group| group::read_as_members(group, &titles))
        })
    }

    /// The picker's people (`group::invites`), of the answer `people` of `group_people`, as JSON.
    pub fn group_invites(&self, topic: &str, people: &str) -> Vec<Invites> {
        let people: wire::GroupPeople = serde_json::from_str(people).unwrap_or_default();
        self.with(|chat| {
            let group = chat.group_of(Some(topic));
            group.map_or_else(Vec::new, |group| group::invites(group, &people.people))
        })
    }

    /// What adding the person called `name` means (`group::adding_person`).
    pub fn group_adding_person(&self, topic: &str, name: &str, all: bool) -> String {
        self.with(|chat| {
            let group = chat.group_of(Some(topic));
            group.map_or_else(String::new, |group| group::adding_person(group, name, all))
        })
    }

    /// The picker's agents (`group::joins`), for `group`'s chat or a new group, with the chats
    /// picked so far and the snapshot's `harnesses` as JSON.
    pub fn group_joins(
        &self,
        group: Option<String>,
        picked: Vec<String>,
        harnesses: &str,
    ) -> Vec<Joins> {
        let harnesses = crate::harnesses::read(harnesses);
        let picked: Vec<&str> = picked.iter().map(String::as_str).collect();
        self.with(|chat| {
            let topics = chat.state.topics.values();
            group::joins(topics, chat.group_of(group.as_deref()), &picked, &harnesses)
        })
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
    pub show_live_diffs: bool,
    pub running: bool,
    /// How much of the agent's work shows (`transcript::ViewMode`).
    pub mode: crate::transcript::ViewMode,
    /// Where the reader's local days start, in ms, ascending, covering the
    /// chat's messages, as the app's calendar has them (`row_look::day_of`).
    pub day_starts: Vec<i64>,
}

impl From<KitRowsOptions> for rows::RowsOptions {
    fn from(o: KitRowsOptions) -> Self {
        rows::RowsOptions {
            rows: o.rows as usize,
            show_thinking: o.show_thinking,
            show_tool_calls: o.show_tool_calls,
            show_live_diffs: o.show_live_diffs,
            running: o.running,
            mode: o.mode,
        }
    }
}

/// A row: one shown message, or a folded run of them, by index.
#[derive(uniffi::Record)]
pub struct KitRow {
    pub id: String,
    pub messages: Vec<u32>,
    /// It starts a day, the row before it ending on another.
    pub day: bool,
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
    /// The receipt's one line (`question::receipt`).
    pub receipt_line: Option<crate::question::Receipt>,
    /// Each question as last shown, by its menu's place in `menus`, with the
    /// owner's typed replies to it (`asked`).
    pub asked: Vec<KitAsked>,
    pub titles: Vec<String>,
    /// Its last menu's note, as its look says it (`row_look::asked_note`).
    pub note: Option<String>,
}

/// A question as last shown: its menu's place in its thread's `menus`, and
/// the IDs of the owner's replies to it, among the thread's `replies`.
#[derive(uniffi::Record)]
pub struct KitAsked {
    pub menu: u32,
    pub replies: Vec<String>,
}

/// A run of routine team updates, folded under its first card, whose ID it
/// carries; messages packed.
#[derive(uniffi::Record)]
pub struct KitRoutineRun {
    pub id: String,
    pub updates: u32,
    /// "1 routine team update" or "N routine team updates".
    pub title: String,
    pub messages: Vec<u8>,
    /// Each message's row, in `messages`' order (`row_look::run_looks`).
    pub looks: Vec<crate::row_look::MessageLook>,
}

/// What a chat draws (`rows::ChatRows`); messages packed.
#[derive(uniffi::Record)]
pub struct KitChatRows {
    pub start: u32,
    pub earlier: bool,
    pub shown: Vec<u8>,
    /// Each shown message's row (`row_look`), in `shown`'s order.
    pub looks: Vec<crate::row_look::MessageLook>,
    pub rows: Vec<KitRow>,
    pub status: Option<Vec<u8>>,
    pub threads: Vec<KitQuestionThread>,
    pub routine: Vec<KitRoutineRun>,
    pub interrupted: Vec<String>,
    /// The quiet lines between the rows of a chat of the message log.
    pub lines: Vec<LogLine>,
}

pub(crate) fn kit_rows(
    list: &[Message],
    day_starts: &[i64],
    drawn: rows::ChatRows,
    lines: Vec<LogLine>,
    group: Option<&wire::TopicGroup>,
) -> KitChatRows {
    let day = crate::row_look::day_of(day_starts);
    let days = crate::row_look::days(&drawn, &day);
    let looks = crate::row_look::looks(list, &drawn, &day, group);
    KitChatRows {
        start: drawn.start as u32,
        earlier: drawn.earlier,
        shown: pack(&drawn.shown),
        looks,
        rows: drawn
            .rows
            .into_iter()
            .zip(days)
            .map(|(r, day)| KitRow {
                id: r.id,
                messages: r.messages.into_iter().map(|i| i as u32).collect(),
                day,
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
                receipt_line: t
                    .receipt
                    .as_ref()
                    .and_then(|m| m.answered.as_ref())
                    .map(crate::question::receipt),
                asked: {
                    let menus: Vec<_> = t.menus().collect();
                    t.asked()
                        .iter()
                        .filter_map(|a| {
                            let menu = menus.iter().position(|m| {
                                m.question
                                    .as_ref()
                                    .is_some_and(|q| std::ptr::eq(q, a.question))
                            })?;
                            Some(KitAsked {
                                menu: menu as u32,
                                replies: a.replies.iter().map(|r| r.id.clone()).collect(),
                            })
                        })
                        .collect()
                },
                titles: t.titles(),
                note: t.menus().last().and_then(crate::row_look::asked_note),
            })
            .collect(),
        routine: drawn
            .routine
            .iter()
            .map(|run| KitRoutineRun {
                id: run.id.clone(),
                updates: run.updates as u32,
                title: run.title(),
                messages: pack(&run.messages),
                looks: crate::row_look::run_looks(list, run, &day),
            })
            .collect(),
        interrupted: drawn.interrupted,
        lines,
    }
}

#[uniffi::export]
impl ChatEngine {
    /// What a chat draws of its messages: the window of its newest
    /// `options.rows` rows, as `rows::chat_rows` works it out.
    pub fn rows(&self, topic: Option<String>, mut options: KitRowsOptions) -> KitChatRows {
        let starts = std::mem::take(&mut options.day_starts);
        let options = options.into();
        self.with(|chat| {
            let list = chat.drawn(&chat::key(topic.as_deref()));
            let drawn = rows::chat_rows(list, &options);
            let logged = chat.logged(topic.as_deref());
            let lines = logged.map_or_else(Vec::new, |logged| logged.lines(&drawn));
            kit_rows(list, &starts, drawn, lines, chat.group_of(topic.as_deref()))
        })
    }

    /// How many rows a chat's messages from `from` on draw.
    pub fn row_count(&self, topic: Option<String>, from: u32, options: KitRowsOptions) -> u32 {
        let options = options.into();
        self.with(|chat| {
            rows::row_count(
                chat.drawn(&chat::key(topic.as_deref())),
                from as usize,
                &options,
            ) as u32
        })
    }

    /// What a reply to a message names (`Chat::replied`).
    pub fn replied(&self, topic: Option<String>, id: &str) -> String {
        self.with(|chat| chat.replied(topic.as_deref(), id))
    }

    /// The frame to send as this device begins to show the chat `topic`, or none any more, if the
    /// server takes it (`Chat::live_text_frame`).
    pub fn live_text_frame(&self, topic: Option<String>) -> Option<String> {
        let frame = self.with(|chat| chat.live_text_frame(topic.as_deref()));
        frame.map(|frame| frame.to_string())
    }

    /// The link is gone (`Chat::unlinked`).
    pub fn unlinked(&self) {
        self.with(|chat| chat.unlinked());
    }

    /// Draws a chat of the message log anew (`Chat::draw_logged`): its rows, what a reply quotes and
    /// what is spoken are of the last drawing. How long until it is to be called again though nothing
    /// changed.
    pub fn draw_logged(&self, topic: &str, book: &KitLogBook, now_ms: i64) -> Option<i64> {
        self.with(|chat| chat.draw_logged(topic, &mut book.book(), now_ms))
    }

    /// Whether a chat is drawn from its messages, with a `log` or without (`Chat::draws_messages`).
    pub fn draws_messages(&self, topic: &str) -> bool {
        self.with(|chat| chat.draws_messages(topic))
    }

    /// When the oldest and the newest message a chat draws were said.
    pub fn drawn_span(&self, topic: &str) -> Option<KitLogSpan> {
        let (oldest, newest) = self.with(|chat| chat.drawn_span(topic))?;
        Some(KitLogSpan { oldest, newest })
    }

    /// Where a message a chat draws stands among them.
    pub fn drawn_at(&self, topic: &str, id: &str) -> Option<u32> {
        self.with(|chat| Some(chat.drawn_at(topic, id)? as u32))
    }

    /// The messages a chat draws that have attachments, packed.
    pub fn drawn_media(&self, topic: &str) -> Vec<u8> {
        let has_files = |message: &&Message| !message.blobs.is_empty();
        self.with(|chat| pack(chat.drawn(topic).iter().filter(has_files)))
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
/// sender, or format is not one the kit knows. An app isn't told which transcript entries one
/// stands for, so `upsert` fills those in.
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
        routine: m.routine,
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
        always: parsed(&m.always),
        deny_words: m.deny_words,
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
        notice: None,
        marks: parsed(&m.marks),
        marked: m
            .marked
            .map(|list| list.into_iter().map(wire_blob).collect()),
        spoken: parsed(&m.spoken),
        page_marks: parsed(&m.page_marks),
        mentions: parsed(&m.mentions),
        note: parsed(&m.note),
        in_group: None,
        edits: Vec::new(),
        edit_lines: Vec::new(),
        parts: Vec::new(),
        tool_keys: Vec::new(),
        edits_link: None,
        id: m.id,
        topic: m.topic,
        ts: m.ts,
        text: m.text,
        reply_prompt: m.reply_prompt,
        reply_to: m.reply_to,
        client_id: m.client_id,
        edited: m.edited,
        error: m.error,
        went_to: Vec::new(),
        unsent: None,
        first_ms: None,
        device: None,
        due: false,
        unheard: 0,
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
        sources: Vec::new(),
        said_ms: Vec::new(),
        log_chat: None,
        call: None,
        row: None,
        unlogged: false,
        writing: false,
        writing_settled: 0,
        writing_done: false,
        page: m.page,
        anchor: m.anchor,
        rev: m.rev,
    })
}

#[uniffi::export]
impl ChatEngine {
    /// Inserts or replaces messages an app made, as frames' messages are.
    pub fn upsert(&self, messages: Vec<KitMessage>) -> KitReport {
        let mut messages: Vec<Message> = messages.into_iter().filter_map(from_kit).collect();
        self.with(|chat| {
            // What the app is not told of one held already stays with it.
            for message in &mut messages {
                if let Some(held) = chat.find(message.topic.as_deref(), &message.id) {
                    message.sources = held.sources.clone();
                    message.said_ms = held.said_ms.clone();
                    message.log_chat = held.log_chat.clone();
                    message.in_group = held.in_group.clone();
                    message.call = held.call.clone();
                }
            }
            chat.upsert_all(messages);
            report(chat, vec![], false)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A message the app hands back still names the row it becomes.
    #[test]
    fn a_message_handed_back_names_the_same_row() {
        let engine = ChatEngine::new();
        let own = serde_json::json!({"id": "1000000", "topic": "42", "from": "owner", "ts": 1000,
            "kind": "text", "format": "plain", "text": "Mine", "sources": ["a/1"]});
        engine.apply(json(
            &serde_json::json!({"type": "message", "seq": 1, "message": own}),
        ));
        engine.upsert(vec![KitMessage {
            id: "1000000".into(),
            topic: Some("42".into()),
            from: "owner".into(),
            ts: 1000,
            kind: "text".into(),
            text: "1000000".into(),
            format: "plain".into(),
            bold: vec![],
            buttons: vec![],
            reply_prompt: false,
            reply_to: None,
            blobs: vec![],
            client_id: None,
            edited: None,
            delivery: None,
            receipt: None,
            cancellable: false,
            error: None,
            reason: None,
            refusal: None,
            history: false,
            quiet: false,
            routine: false,
            transcript: None,
            interrupted: false,
            responses: None,
            thinking: None,
            progress: None,
            progress_update: None,
            progress_item: None,
            question: None,
            answered: None,
            approval: None,
            always: None,
            deny_words: false,
            secret: None,
            links: None,
            same: Some(vec!["1000000".into()]),
            alert: None,
            page: None,
            timer: None,
            anchor: None,
            refs: None,
            origin: None,
            marks: None,
            marked: None,
            spoken: None,
            page_marks: None,
            mentions: None,
            note: None,
            rev: 0,
        }]);
        engine.with(|chat| {
            let own = chat.find(Some("42"), "1000000").unwrap();
            assert_eq!(own.sources, ["a/1"]);
        });
    }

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
