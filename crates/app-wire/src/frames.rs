//! The app protocol's request and reply frames (docs/app-protocol.md,
//! "Authentication" and "Requests"). Each is read or written without its
//! `type`, which [`tagged`] adds; the schema names each frame's type. Not
//! `#[typeshare]`: clients build and read these frames by hand.

use crate::{Mark, PageMark, ProgressItemTarget, Refusal, Rev};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Number, Value};
use std::collections::BTreeMap;

/// `body` as the frame `kind`: its fields and `type`.
pub fn tagged<T: Serialize>(kind: &str, body: &T) -> Value {
    let mut frame = serde_json::to_value(body).unwrap_or_else(|_| Value::Object(Map::new()));
    if let Value::Object(fields) = &mut frame {
        fields.insert("type".into(), Value::String(kind.into()));
    }
    frame
}

/// A field that is `Some` whenever present, `null` too.
fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

// Authentication.

/// `pair`: a new device's first frame, with a code from `vendetta app pair`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct Pair {
    #[serde(default)]
    pub code: Option<String>,
    /// The device's name as the owner sees it; `iPhone` when absent.
    #[serde(default)]
    pub device_name: Option<String>,
}

/// `hello`: a paired device's first frame.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct Hello {
    #[serde(default)]
    pub token: Option<String>,
    /// The server epoch the client's events came from; empty for none.
    #[serde(default)]
    pub epoch: Option<String>,
    /// The last event the client applied.
    #[serde(default)]
    pub cursor: Option<Cursor>,
    /// `"stream"`: after the first frame, every frame continues one deflate
    /// stream (`Features::deflate_stream`).
    #[serde(default)]
    pub deflate: Option<String>,
    /// `false`: send no live edits (`Message::edits`) on this connection.
    /// Absent means true. `live_diffs` changes it while connected.
    #[serde(default)]
    pub live_diffs: Option<bool>,
}

/// An event sequence number, as a decimal string or a number.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Cursor {
    Text(String),
    Number(u64),
}

impl Cursor {
    /// Its number; 0 when unreadable.
    pub fn seq(&self) -> u64 {
        match self {
            Cursor::Text(text) => text.parse().unwrap_or(0),
            Cursor::Number(number) => *number,
        }
    }
}

/// `paired`: the reply to `pair`; the token is shown once.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Paired {
    pub device: String,
    pub token: String,
}

/// Why a request or connection was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// Nothing ran; ask again shortly.
    Busy,
    /// The request was refused.
    Request,
    /// The pairing code was refused.
    Pairing,
    /// The device is not paired, or was revoked.
    Unauthorized,
    /// The frame was not JSON.
    Invalid,
}

/// `error`: a refused request, or a refused connection before it closes.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ErrorFrame {
    pub code: ErrorCode,
    /// The refused request's `type`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    /// The refused request's own `request` ID as sent, `null` when it had none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    /// Why, when the refusal has a code (`worker_unreachable`, …); `message` its sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<crate::Refusal>,
    pub message: String,
}

/// A frame with nothing but its `type`: `ping`, `tasks`, and
/// `web_push_unsubscribe`; `pong`, `push_registered`, `web_push_registered`,
/// and `web_push_unregistered`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct Bare {}

// Sends.

/// `send`: a message to a chat.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct SendRequest {
    /// The device's own ID for the send, 1 to 64 bytes.
    #[serde(default)]
    pub client_id: Option<String>,
    /// Absent or `null` for the root chat.
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    /// A message in the same chat, one response of a running turn as `{id}~{index}`, or a log
    /// row as its message's ID, `CHAT.KEY`.
    #[serde(default)]
    pub reply_to: Option<String>,
    #[serde(default)]
    pub progress_item: Option<ProgressItemTarget>,
    /// The chats, tasks, and photos the text names as `@Name`.
    #[serde(default)]
    pub mentions: Option<Vec<Mention>>,
    #[serde(default)]
    pub attachments: Option<Vec<SendAttachment>>,
    /// The page blob the message is sent from.
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub marks: Option<Vec<Mark>>,
    #[serde(default)]
    pub page_marks: Option<Vec<PageMark>>,
    /// Sent again: how long ago, by the device's clock, it was first written to a server.
    #[serde(default)]
    pub ago_ms: Option<i64>,
}

/// What a text names as `@Name`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct Mention {
    /// `agent`, `task`, or `photo`.
    #[serde(default)]
    pub kind: Option<String>,
    /// An agent's chat, a task's ID, or a photo's place among the attachments from 1.
    #[serde(default)]
    pub id: Option<String>,
}

/// A `send`'s or `agents create`'s attachment: inline `data`, or an `upload`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct SendAttachment {
    /// `photo`, `voice`, `document`, or `video`.
    #[serde(default)]
    pub kind: Option<String>,
    /// A complete upload's ID, for a video or document.
    #[serde(default)]
    pub upload: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
    /// Base64.
    #[serde(default)]
    pub data: Option<String>,
    #[serde(default)]
    pub file_name: Option<String>,
    /// Whole seconds, as the device declares; a voice note's is measured.
    #[serde(default)]
    pub duration: Option<Number>,
    /// The `marks` numbers on this picture.
    #[serde(default)]
    pub marks: Option<Vec<u32>>,
}

/// `sent`: the send is on its way.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Sent {
    pub client_id: String,
    /// The message made.
    pub id: String,
    /// Once its agent's computer has it, or it was refused: the device keeps it no longer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<crate::Outcome>,
}

/// `send_failed`: nothing was sent.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct SendFailed {
    pub client_id: String,
    /// A sandbox refusal's reason, `message` the worker's sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Refusal>,
    /// It may have arrived earlier, longer ago than the server knows: only the owner sends it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsure: bool,
    pub message: String,
}

/// `press`: a button on a message.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct Press {
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    /// The button's `data`.
    #[serde(default)]
    pub data: Option<String>,
    /// A secret save's vault, as the owner saw it picked.
    #[serde(default)]
    pub vault: Option<String>,
    /// A secret ask's answer, with its choice, or why a plan is rejected, with
    /// Reject: what the owner typed. Kept nowhere; its `Debug` shows only its
    /// length.
    #[serde(default)]
    pub value: Option<crate::SecretText>,
    /// The device's own ID for the press, 1 to 64 bytes.
    #[serde(default)]
    pub request: Option<String>,
}

/// `read`: one chat read up to a message, or `reads`, many at once.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct ReadRequest {
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub upto: Option<String>,
    #[serde(default)]
    pub n: Option<Rev>,
    #[serde(default)]
    pub log_chat: Option<String>,
    /// Up to 2000 chats.
    #[serde(default)]
    pub reads: Option<Vec<ReadMark>>,
}

/// One chat of a `read`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct ReadMark {
    #[serde(default)]
    pub topic: Option<String>,
    /// The message ID read up to.
    #[serde(default)]
    pub upto: Option<String>,
    /// In a chat with a `log`, the place of the newest row read; beside `upto`, which is then the
    /// newest live message that is no row.
    #[serde(default)]
    pub n: Option<Rev>,
    /// The chat in the log `n` is a place of, its `LogChat::id`: a chat can get another. Without
    /// it, or of another than the chat has now, `n` moves nothing.
    #[serde(default)]
    pub log_chat: Option<String>,
}

// Blobs and media.

/// `fetch`: a blob's bytes.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct Fetch {
    #[serde(default)]
    pub blob: Option<String>,
    /// Sent back as a refusal's `id`.
    #[serde(default)]
    pub request: Option<String>,
}

/// `blob`: the reply to `fetch`.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Blob {
    pub blob: String,
    pub mime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    /// Seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<u32>,
    /// The owner's own recording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// Base64.
    pub data: String,
}

/// `media`: a URL to stream a video, audio, or uploaded file.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct MediaRequest {
    #[serde(default)]
    pub request: Option<String>,
    #[serde(default)]
    pub blob: Option<String>,
}

/// `media_result`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct MediaResult {
    pub request: String,
    pub ok: bool,
    /// A path under `/media/` on this server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_ms: Option<i64>,
    /// A copy kept once and removed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gone: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

// The device.

/// `command`: command mode on or off.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct CommandMode {
    #[serde(default)]
    pub on: Option<bool>,
    /// The chat the owner looks at: its `fleet_key`, else its `conversation`.
    #[serde(default)]
    pub looking_at: Option<String>,
}

/// `live_diffs`: whether this connection gets live edits (`Message::edits`).
/// Turning them on sends the running turns' held edits at once.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct LiveDiffs {
    #[serde(default)]
    pub on: Option<bool>,
}

/// `presence`: whether the app is in the foreground, and on which chat.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct Presence {
    #[serde(default)]
    pub foreground: Option<bool>,
    #[serde(default)]
    pub topic: Option<String>,
}

/// `live_text`: the chat whose reply this connection shows as it is written, from its beginning
/// again; without one, none any more. Only to a server with `features.live_text`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct LiveText {
    #[serde(default)]
    pub topic: Option<String>,
}

/// `reply_text`: what is new of the reply the chat's agent writes, to the connections that asked for
/// it alone. Never replayed, and kept nowhere.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ReplyText {
    pub topic: String,
    /// What is held of a reply being written goes first, but the blocks with a `source`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reset: bool,
    /// In the order they were written.
    #[serde(default)]
    pub blocks: Vec<TextBlock>,
}

/// A block of that reply, and what is new of it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TextBlock {
    pub block: String,
    /// Where `text` goes, in UTF-8 bytes of the block so far, in place of what is held past it. A
    /// block not held is passed over unless this is 0.
    pub at: u32,
    pub text: String,
    /// The block is whole, and is the row of this `source`: it goes as that is held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// It is no part of the reply after all, also after its `source`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
}

/// `push_token`: the device's APNs token.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct PushToken {
    /// Hex.
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub sandbox: Option<bool>,
    /// The app's bundle identifier, its pushes' APNs topic.
    #[serde(default)]
    pub bundle: Option<String>,
}

/// `live`: the device's Live Activity tokens.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct Live {
    /// The push-to-start token, hex.
    #[serde(default)]
    pub start: Option<String>,
    #[serde(default)]
    pub activities: Option<Vec<LiveActivityToken>>,
    /// The status activity's switch; on unless false.
    #[serde(default)]
    pub status: Option<bool>,
    /// What the app says of iOS's state, for the log.
    #[serde(default)]
    pub info: Option<Map<String, Value>>,
}

/// One running Live Activity.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct LiveActivityToken {
    #[serde(default)]
    pub key: Option<String>,
    /// Its update token, hex.
    #[serde(default)]
    pub token: Option<String>,
}

/// `live_registered`: what the server holds for the device.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct LiveRegistered {
    /// A push-to-start token is held.
    pub start: bool,
    pub activities: usize,
    pub status: bool,
}

/// `web_push_subscribe`: a browser's push subscription.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct WebPushSubscribe {
    /// The server key it was made with (`features.web_push_key`).
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub subscription: WebPushSubscription,
}

/// A browser's `PushSubscription` as JSON.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct WebPushSubscription {
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub keys: WebPushKeys,
}

/// A push subscription's keys, base64url.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct WebPushKeys {
    #[serde(default)]
    pub p256dh: Option<String>,
    #[serde(default)]
    pub auth: Option<String>,
}

// Tasks, narration, transcription, queue, timers.

/// `tasks`: the reply to `tasks`, the owner's personal tasks.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct TaskList {
    /// A plugin serves tasks and every one was read.
    pub available: bool,
    /// Why they are unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Each task's fields, as the tasks plugin gives them: `id`, `hash`,
    /// `title`, `details`, `status`, `priority`, `scheduled`, `deadline`,
    /// `snoozed_until`, `next_reminder`, `reminder_times`, `project_ids`, `updated_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks: Option<Vec<Map<String, Value>>>,
    /// The tasks plugin's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<Value>,
    /// The tasks plugin's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<Value>,
    /// The tasks plugin's: project IDs' names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_names: Option<Value>,
    /// Changes not yet written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<usize>,
}

/// `narrate`: text read aloud.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct Narrate {
    #[serde(default)]
    pub request: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
}

/// `narration_part`: one piece's audio.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct NarrationPart {
    pub request: String,
    pub index: u32,
    pub mime: String,
    /// Base64.
    pub data: String,
    /// Seconds, to a tenth.
    pub length: f64,
}

/// `narration_result`: the reading ended.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct NarrationResult {
    pub request: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parts: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `transcribe`: a short recording's words.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct Transcribe {
    #[serde(default)]
    pub request: Option<String>,
    #[serde(default)]
    pub voice: Voice,
}

/// A recording, base64.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct Voice {
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub data: Option<String>,
}

/// `transcribe_result`.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct TranscribeResult {
    pub request: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `queue`: an edit of an agent chat's queued messages.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct QueueEdit {
    /// The device's own ID for the edit.
    #[serde(default)]
    pub request: Option<String>,
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
    /// The queued message.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub mentions: Option<Vec<Mention>>,
    /// Where a moved message goes, from 0.
    #[serde(default)]
    pub index: Option<Number>,
}

/// `queue_result`.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct QueueResult {
    pub request: String,
    pub ok: bool,
    /// The message added, `null` for any other edit.
    pub id: Option<String>,
}

/// `timer`: cancel a running timer a chat shows.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct TimerRequest {
    #[serde(default)]
    pub request: Option<String>,
    /// `cancel`.
    #[serde(default)]
    pub action: Option<String>,
    /// The timer's alert ID.
    #[serde(default)]
    pub id: Option<String>,
    /// The chat it is cancelled from.
    #[serde(default)]
    pub topic: Option<String>,
}

/// `timer_result`.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct TimerResult {
    pub request: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

// Pages and plugin UI.

/// `page`: a page action.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct PageRequest {
    #[serde(default)]
    pub request: Option<String>,
    /// `pin`, `unpin`, `open`, `load`, `save`, `watch`, or `unwatch`.
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub args: PageArgs,
}

/// A page action's arguments.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct PageArgs {
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub blob: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
    /// `save`'s JSON, the page's own.
    #[serde(default, deserialize_with = "present")]
    pub data: Option<Value>,
}

/// `page_result`.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct PageResult {
    pub request: String,
    pub ok: bool,
    /// The action's answer: `open`'s page, `load`'s saved JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Refusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `ui_open`: a plugin page, then its patches while open.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct UiOpen {
    #[serde(default)]
    pub request: Option<String>,
    #[serde(default)]
    pub plugin: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
}

/// `ui_close`: no more patches of that page.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct UiClose {
    #[serde(default)]
    pub plugin: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
}

/// `ui_keys`: the bare letters the owner's web keys bind now, so no plugin
/// page's letter takes one.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct UiKeys {
    pub taken: Vec<String>,
}

/// `ui_page`: the reply to `ui_open`, a page whole, or `gone`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct UiPage {
    pub plugin: String,
    pub page: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rev: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    /// Its nodes by key, as docs/plugin-ui.md has them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodes: Option<Map<String, Value>>,
    /// The page no longer exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gone: Option<bool>,
    /// The `ui_open` it answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

/// `ui_action`: a plugin page node's action.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct UiAction {
    #[serde(default)]
    pub request: Option<String>,
    #[serde(default)]
    pub plugin: Option<String>,
    #[serde(default)]
    pub node: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
    /// A list node's item, from 0.
    #[serde(default)]
    pub item: Option<Number>,
    /// A choice node's choice, from 0.
    #[serde(default)]
    pub choice: Option<Number>,
    #[serde(default)]
    pub context: UiContext,
}

/// What a device adds to a `ui_action`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct UiContext {
    /// The chat it was chosen on.
    #[serde(default)]
    pub topic: Option<String>,
    /// A secret a connect asks for.
    #[serde(default)]
    pub secret: Option<String>,
    /// A source's search.
    #[serde(default)]
    pub query: Option<String>,
    /// Where a source's next page starts.
    #[serde(default)]
    pub cursor: Option<String>,
    /// An `ask`'s fields, `{ID: text}`.
    #[serde(default)]
    pub fields: Option<BTreeMap<String, String>>,
}

/// `ui_action_result`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct UiActionResult {
    pub request: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    /// A page or app route to follow: `{page}` or `{navigate}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<Value>,
    /// A `new_project` source's items, the plugin's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

// Requests by action.

/// `schedule`, `task`, `agents`, and `projects`: an action on the worker.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct ActionRequest {
    /// The device's own ID for the request, 1 to 64 bytes.
    #[serde(default)]
    pub request: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
    /// The action's arguments, by action: docs/app-protocol.md.
    #[serde(default)]
    pub args: Value,
}

/// `notes`: notes between the people of a shared chat.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct NotesRequest {
    #[serde(default)]
    pub request: Option<String>,
    /// `people` or `add`.
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub args: NotesArgs,
}

/// A `notes` action's arguments.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct NotesArgs {
    #[serde(default)]
    pub topic: Option<String>,
    /// `add`'s note.
    #[serde(default)]
    pub text: Option<String>,
    /// `add`'s people named, by name.
    #[serde(default)]
    pub mentions: Option<Vec<String>>,
}

/// `log`: chats read from the message log.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct LogRequest {
    #[serde(default)]
    pub request: Option<String>,
    /// `computers`, `chats`, `page`, `changes`, `file` or `delete`.
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub args: LogArgs,
}

/// A `log` action's arguments.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LogArgs {
    /// The computer, for all but `computers`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    /// `computers`: also who shares chats with the owner.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub people: bool,
    /// `page`'s and `delete`'s chat, and that of a `file` someone shares.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    /// `chats`: those after this one, its `ts` and `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<(crate::Millis, String)>,
    /// `page`: the rows before this place, else the newest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<crate::Rev>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// `page`: so many rows were missing between those the app had, and it reads the chat again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<u32>,
    /// `changes`: what came after this place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<crate::LogPlace>,
    /// `changes`: the chats whose rows to send, 32 at most.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open: Vec<String>,
    /// `file`'s hash, and where its part begins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<crate::Rev>,
}

/// `{kind}_result`: the answer to an action request.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
pub struct ActionResult {
    pub request: String,
    pub action: String,
    pub ok: bool,
    /// The action's answer, by action: docs/app-protocol.md.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// The worker got the request and its outcome is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncertain: Option<bool>,
    /// A sandbox refusal's reason, `message` the worker's sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Refusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
