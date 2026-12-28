//! What a router needs of its platform: the `Transport` trait, the owner's
//! input as the router reads it, rendered messages, and the settings and limits
//! every platform shares.

use crate::{app_wire, inbox, marks, router, spoken};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use vendetta_media::{RemoteDocument, RemotePhoto, RemoteVoice};

pub use tempfile::TempPath as StagedTemp;

/// How often a running messaging plugin asks its worker again whether it can
/// transcribe and narrate: a person's voice comes from the admin, over a link
/// that may come and go.
pub const VOICE_RECHECK: Duration = Duration::from_secs(10);

/// [`VOICE_RECHECK`], or `VENDETTA_TEST_VOICE_RECHECK_MS` in a test.
pub fn voice_recheck() -> Duration {
    crate::timer("VOICE_RECHECK", VOICE_RECHECK)
}

/// The platform no longer has the resource a request named: a message, a
/// channel. A new message reaches a live chat and is refused by a lost one.
#[derive(Debug)]
pub struct RejectedScope(pub &'static str);

impl std::fmt::Display for RejectedScope {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for RejectedScope {}

#[derive(Debug)]
pub struct RateLimited(pub Duration);

impl std::fmt::Display for RateLimited {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Discord rate limited; bounded retry unavailable")
    }
}

impl std::error::Error for RateLimited {}

/// What an agent's status card says, for transports with native status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusKind {
    Approval,
    Question,
    Blocked,
    Running,
    /// An idle manager whose team still works: ready for messages, not done.
    TeamWorking,
    Ready,
    Unknown,
    Exited,
}

impl StatusKind {
    pub fn rank(self) -> u8 {
        match self {
            Self::Blocked => 0,
            Self::Approval => 1,
            Self::Question => 2,
            Self::Unknown => 3,
            Self::Running | Self::TeamWorking => 4,
            Self::Ready => 5,
            Self::Exited => 6,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Approval => "Approval required — resolve locally",
            Self::Question => "Question awaiting an answer",
            Self::Blocked => "Routing blocked — inspect agent",
            Self::Running => "Running",
            Self::TeamWorking => "Team working",
            Self::Ready => "Ready",
            Self::Unknown => "Unknown — status not verified",
            Self::Exited => "Exited",
        }
    }

    pub fn color(self) -> u32 {
        match self {
            Self::Approval | Self::Question | Self::Blocked => 0xd99a21,
            Self::Running | Self::TeamWorking => 0x3b82f6,
            Self::Ready => 0x2e8b57,
            Self::Unknown | Self::Exited => 0x747f8d,
        }
    }
}

/// One agent's line on the status cards and dashboard.
#[derive(Clone)]
pub struct StatusEntry {
    pub project: String,
    pub project_id: Option<String>,
    pub title: String,
    pub provider: String,
    pub kind: StatusKind,
    pub detail: Option<String>,
    pub updated_ms: i64,
    pub channel_url: String,
    pub latest_url: Option<String>,
    pub control_token: Option<String>,
    pub can_stop: bool,
    /// Set on a member none of whose managers share its project: its oldest
    /// manager in another project.
    pub managed_by: Option<ManagedBy>,
}

/// The manager a member in another project is marked with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagedBy {
    pub title: String,
    /// The manager's channel, when the platform links it.
    pub url: Option<String>,
}

#[derive(Clone, Copy)]
pub struct DashboardHealth {
    pub observed_ms: i64,
    pub available: bool,
}

/// A dashboard control the owner pressed.
#[derive(Debug, PartialEq, Eq)]
pub enum DashboardAction {
    Refresh,
    View { filter: String, page: usize },
}

/// How a transport with native status (`status_root`) draws its cards and
/// control dashboard, and reads the dashboard's controls.
pub trait StatusDrawing: Send + Sync {
    fn card(&self, entry: &StatusEntry) -> Rendered;
    fn dashboard(&self, entries: &[StatusEntry], health: &DashboardHealth) -> Vec<Rendered>;
    fn view(
        &self,
        entries: &[StatusEntry],
        health: &DashboardHealth,
        filter: &str,
        page: usize,
    ) -> Rendered;
    fn inactive_dashboard(&self, first_url: Option<&str>) -> Rendered;
    fn action(&self, data: &str) -> Option<DashboardAction>;
}

/// What a chat platform's question message and its reply prompt start with.
pub const QUESTION_PREFIX: &str = "Vendetta question:\n";
pub const QUESTION_REPLY_PREFIX: &str = "Vendetta question reply:\n";

/// Literal text with explicit UTF-16 bold ranges, never parsed as user Markdown.
/// `code` ranges are someone else's words: platforms show them so that no
/// markup, mention, link, or command in them is live.
#[derive(Default)]
pub struct StyledText {
    pub text: String,
    pub bold: Vec<(usize, usize)>,
    pub code: Vec<(usize, usize)>,
    pub units: usize,
}

impl StyledText {
    pub(crate) fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.units += text.encode_utf16().count();
    }

    pub(crate) fn push_bold(&mut self, text: &str) {
        let start = self.units;
        self.push(text);
        if self.units > start {
            self.bold.push((start, self.units));
        }
    }

    pub(crate) fn push_code(&mut self, text: &str) {
        let start = self.units;
        self.push(text);
        if self.units > start {
            self.code.push((start, self.units));
        }
    }
}

/// The newest `limit` UTF-16 units of live text. A cut starts at a nearby line,
/// else word, boundary behind an ellipsis line, and keeps a quote's marker and
/// the marks of the response it cuts.
pub fn utf16_tail(text: &str, limit: usize) -> std::borrow::Cow<'_, str> {
    const MARK: &str = "…\n";
    const QUOTE: &str = "> ";
    if text.encode_utf16().count() <= limit {
        return text.into();
    }
    // Reserve room for every marker so the result never exceeds `limit`.
    let marks = |response: &str| {
        let (.., words) = vendetta_protocol::response_of(response);
        response[..response.len() - words.len()]
            .encode_utf16()
            .count()
    };
    // And the U+2029 before a response's own.
    let marked = (text.split('\u{2029}').map(marks).max())
        .filter(|marks| *marks > 0)
        .map_or(0, |marks| marks + 1);
    let budget = limit.saturating_sub(MARK.encode_utf16().count() + QUOTE.len() + marked);
    let mut units = 0;
    let mut cut = text.len();
    for (offset, ch) in text.char_indices().rev() {
        if units + ch.len_utf16() > budget {
            break;
        }
        units += ch.len_utf16();
        cut = offset;
    }
    let tail = &text[cut..];
    let skip = if text[..cut].ends_with('\n') {
        0
    } else if let Some(line) = tail[..tail.floor_char_boundary(1024)].find('\n') {
        line + 1
    } else if let Some((space, ch)) = tail[..tail.floor_char_boundary(128)]
        .char_indices()
        .find(|(_, ch)| ch.is_whitespace())
    {
        space + ch.len_utf8()
    } else {
        0
    };
    let mut start = cut + skip;
    // Between a thinking response's two marks: it keeps both.
    if text[..start].ends_with(vendetta_protocol::THINKING) {
        start -= vendetta_protocol::THINKING.len_utf8();
    }
    let line_start = text[..start].rfind('\n').map_or(0, |index| index + 1);
    let quoted = start > line_start && text[line_start..].starts_with(QUOTE);
    // A cut at or inside a response keeps its marks, ahead of the ellipsis.
    let words = vendetta_protocol::response_of(&text[start..]).2;
    let held = match text.len() - words.len() {
        next if next > start => {
            let held = start..next;
            start = next;
            Some(held)
        }
        _ => vendetta_protocol::response_marks(text, start).inspect(|held| {
            start = start.max(held.end);
        }),
    };
    let marks = held.map_or_else(String::new, |held| format!("\u{2029}{}", &text[held]));
    format!(
        "{marks}{MARK}{}{}",
        if quoted { QUOTE } else { "" },
        &text[start..]
    )
    .into()
}

/// Private owner chats with per-conversation topics: Telegram and the native
/// app share owner-chat features such as resets, `/stop`, and the personal hub.
pub(crate) fn owner_chat(platform: &str) -> bool {
    matches!(platform, "telegram" | "app")
}

/// A chat plugin's `idle_timeout` table: when the worker stops managed agents
/// bound to its chats that have been idle.
#[derive(Clone, Copy, Debug, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct IdleTimeoutSettings {
    /// Stop managed agents bound to these chats after they sit idle, with no
    /// question or approval open.
    #[cfg(feature = "testing")]
    pub enabled: bool,
    /// Stop managed agents bound to these chats after they sit idle, with no
    /// question or approval open.
    #[cfg(not(feature = "testing"))]
    pub(crate) enabled: bool,
    /// How long without activity, in seconds, before such an agent is stopped.
    #[cfg(feature = "testing")]
    #[schemars(range(min = 1, max = 9_000_000_000_000_000_i64))]
    pub timeout_secs: u64,
    /// How long without activity, in seconds, before such an agent is stopped.
    #[cfg(not(feature = "testing"))]
    #[schemars(range(min = 1, max = 9_000_000_000_000_000_i64))]
    pub(crate) timeout_secs: u64,
}

impl Default for IdleTimeoutSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            timeout_secs: 6 * 60 * 60,
        }
    }
}

impl IdleTimeoutSettings {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.timeout_secs > 0 && self.timeout_secs <= (i64::MAX as u64) / 1000,
            "idle_timeout.timeout_secs must be positive and fit a millisecond timestamp"
        );
        Ok(())
    }
}

/// A voice note too large for its transport to fetch: no retry fetches it.
#[derive(Debug)]
pub struct OversizedVoice(pub String);

impl std::fmt::Display for OversizedVoice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for OversizedVoice {}

pub(crate) fn oversized_voice(error: &anyhow::Error) -> bool {
    error.downcast_ref::<OversizedVoice>().is_some()
}

/// A chat plugin's `voice` table: your voice notes on its transport.
#[derive(Clone, Copy, Debug, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceSettings {
    /// The most of one voice note, or of all a send's voice together, that is
    /// transcribed, in seconds, 60 to 1800. Apps stop recording there; a longer
    /// note is cut.
    #[schemars(range(min = 60, max = 1800))]
    pub max_seconds: u32,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self { max_seconds: 900 }
    }
}

impl VoiceSettings {
    pub(crate) const MIN_SECONDS: u32 = 60;
    /// What the transcription service takes of one recording.
    pub(crate) const MAX_SECONDS: u32 = 1800;

    pub fn validate(&self) -> Result<()> {
        ensure!(
            (Self::MIN_SECONDS..=Self::MAX_SECONDS).contains(&self.max_seconds),
            "voice.max_seconds must be between {} and {}",
            Self::MIN_SECONDS,
            Self::MAX_SECONDS
        );
        Ok(())
    }
}

pub use vendetta_protocol::Destination;

/// A consumed platform message ID, never message contents or a transient callback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryCursor {
    pub destination: Destination,
    pub message_id: u64,
}

#[derive(Clone)]
pub struct Incoming {
    pub sequence: i64,
    /// The message's own id, the same with every try: where the agent's worker
    /// saves messages, it is saved under it. The device's own from the app;
    /// from another platform the router's, made at the first try.
    pub request: Option<String>,
    /// Exact authorized user-authored input; never an update sequence or callback prompt.
    pub message_id: Option<String>,
    pub destination: Destination,
    /// Persisted atomically with the router's claim, before any owner action.
    pub history: Option<HistoryCursor>,
    /// The adapter verifies the configured owner's identity and allowed chat context.
    pub authorized: bool,
    /// None when this update carries a photo, voice note, or question-button callback.
    pub text: Option<String>,
    /// Exact bot-authored question prompt being replied to, verified by the adapter.
    pub reply_to: Option<String>,
    pub photo: Option<RemotePhoto>,
    pub document: Option<RemoteDocument>,
    pub voice: Option<RemoteVoice>,
    /// Replied-to voice note, verified as owner-authored in the same chat/topic.
    pub reply_voice: Option<RemoteVoice>,
    /// Replied-to image and caption, verified as owner- or this-bot-authored in the same chat/topic.
    pub reply_photo: Option<ReplyPhoto>,
    /// Replied-to file and caption, verified as owner- or this-bot-authored in the same chat/topic.
    pub reply_document: Option<ReplyDocument>,
    /// Replied-to text message, verified as owner- or this-bot-authored in the
    /// same chat/topic; never a question prompt, which sets `reply_to` instead.
    pub reply_text: Option<ReplyText>,
    /// Replied-to item of the agent's Progress, resolved by the app.
    pub reply_item: Option<router::progress::ProgressReply>,
    pub callback: Option<Callback>,
    /// Authorized Telegram album identity, retained even when its media is malformed.
    pub media_group_id: Option<String>,
    pub album_invalid: bool,
    /// Additional members in message order; only populated after quiet collection.
    pub album: Vec<Incoming>,
    #[cfg(feature = "testing")]
    pub album_target: Option<(String, String)>,
    #[cfg(not(feature = "testing"))]
    pub album_target: Option<(String, String)>,
    /// How many members the album has, on each member, when the transport
    /// sends an album whole (the app): it goes once all are in, without the
    /// quiet wait for members still arriving.
    pub album_size: Option<usize>,
    /// The owner's marks on media, checked, for the block the prompt carries
    /// after the text, with any spoken notes still to transcribe; the photos
    /// are their pictures. Set by the app only.
    pub marks: Option<marks::Pending>,
    /// A line the prompt starts with, before the text or a voice note's
    /// transcript: the app's command marker. Set by the app only.
    pub preamble: Option<String>,
    /// Text the prompt ends with, after the owner's words: the command feed's
    /// notice of what waited. Set by the app only.
    pub postscript: Option<String>,
    /// The voice notes this input carries and replies to, once transcribed
    /// off the router thread; it then comes through again with them.
    #[cfg(feature = "testing")]
    pub heard_voice: Option<HeardVoice>,
    #[cfg(not(feature = "testing"))]
    pub heard_voice: Option<HeardVoice>,
    /// The exact agent (ID, process, conversation) a voice Retry is bound to:
    /// the input is refused if the chat's agent is now another.
    #[cfg(feature = "testing")]
    pub expected_agent: Option<(String, String, String)>,
    #[cfg(not(feature = "testing"))]
    pub expected_agent: Option<(String, String, String)>,
    /// What the owner typed for a secret ask, with its choice's press, which
    /// goes to `secret_decide` alone, or for a plan they reject, which its
    /// agent reads. Set by the app only.
    pub secret_value: Option<vendetta_protocol::secrets::SecretValue>,
}

impl Incoming {
    /// Input to this destination carrying nothing yet, and not authorized:
    /// the adapter sets what it verified.
    pub fn new(destination: Destination) -> Self {
        Self {
            sequence: 0,
            request: None,
            message_id: None,
            destination,
            history: None,
            authorized: false,
            text: None,
            reply_to: None,
            photo: None,
            document: None,
            voice: None,
            reply_voice: None,
            secret_value: None,
            reply_photo: None,
            reply_document: None,
            reply_text: None,
            reply_item: None,
            callback: None,
            media_group_id: None,
            album_invalid: false,
            album: Vec::new(),
            album_target: None,
            album_size: None,
            marks: None,
            preamble: None,
            postscript: None,
            heard_voice: None,
            expected_agent: None,
        }
    }

    /// Whether it carries a photo or a file, or replies to one.
    pub(crate) fn has_file(&self) -> bool {
        self.photo.is_some()
            || self.document.is_some()
            || self.reply_photo.is_some()
            || self.reply_document.is_some()
    }
}

/// A voice note and the voice notes it replies to, transcribed, and the
/// agent they were heard for.
#[derive(Clone)]
pub struct HeardVoice {
    /// The exact agent (ID, process, conversation) when the audio went out.
    pub(crate) agent: (String, String, String),
    /// The input's own voice note.
    pub(crate) voice: Option<spoken::Said>,
    /// Replied-to voice notes, by album member (0 is the input itself).
    pub(crate) replies: Vec<(usize, spoken::Said)>,
}

#[derive(Clone)]
pub struct ReplyPhoto {
    pub photo: RemotePhoto,
    pub caption: Option<String>,
}

#[derive(Clone)]
pub struct ReplyDocument {
    pub document: RemoteDocument,
    pub caption: Option<String>,
}

/// The press an app sends for Send now on the owner's waiting message:
/// the agent's turn stops, and what waits for it goes next.
pub const SEND_NOW: &str = "n:now";
/// Deletes the chat it is pressed for, which is over and whose computer is not known.
pub const DELETE_OVER: &str = "x:over";

/// The press an app sends to cancel the owner's message while it waits:
/// never sent to the agent.
pub const CANCEL_WAITING: &str = "n:cancel";
/// What an app queues when the owner stops a chat's agent there: what came before it in the
/// chat and was not sent yet is not sent.
pub const STOP_WAITING: &str = "n:stop";

/// Quoted prompt context only, held in memory: never persisted or a command.
#[derive(Clone)]
pub struct ReplyText {
    pub text: String,
    /// The owner wrote it; otherwise this bot did, for the agent.
    pub owner: bool,
}

#[derive(Clone)]
pub struct Callback {
    pub id: String,
    pub data: String,
    /// Exact bot-authored message clicked, verified by the adapter.
    pub message_id: String,
}

#[derive(Clone, Copy)]
pub enum Format {
    Plain,
    Markdown,
    Question,
}

/// A final reply's video, audio file, or document as kept: its blob, its
/// link's text when that says more than the file's name, and whether it sounds.
#[derive(Clone, Debug, PartialEq)]
pub struct Attached {
    pub blob: app_wire::BlobRef,
    pub label: String,
    pub notify: bool,
}

pub struct Rendered {
    /// Adapter-owned payload; routing does not interpret platform formatting fields.
    pub payload: Value,
}

/// Confirmed input disposition; uncertain outcomes must remain unmarked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputOutcome {
    Accepted,
    Rejected,
}

/// A metadata rename never shares the agent-input uncertainty checkpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenameOutcome {
    Applied,
    /// The platform explicitly rejected the mutation; retry no sooner than this delay.
    Deferred(Duration),
    /// A mutation was attempted but its result could not be confirmed.
    Uncertain,
}

/// The platform explicitly refused a request: nothing was delivered, so a later
/// attempt is not a replay. Rate limits carry the platform's requested delay.
/// A history backfill went over its budget for this tick: nothing was shown,
/// and the router asks again on a later tick.
#[derive(Debug)]
pub struct HistoryDeferred;

impl std::fmt::Display for HistoryDeferred {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("history backfill deferred to a later tick")
    }
}

impl std::error::Error for HistoryDeferred {}

#[derive(Debug)]
pub struct Refused {
    pub retry_after: Option<Duration>,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the platform refused the request; nothing was delivered")
    }
}

impl std::error::Error for Refused {}

/// The platform refused an edit because its message is gone or can no longer
/// hold it: nothing changed, and only a new message can show the update.
#[derive(Debug)]
pub struct MessageGone;

impl std::fmt::Display for MessageGone {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the message to edit is gone or cannot be edited")
    }
}

impl std::error::Error for MessageGone {}

/// A bounded single-line journal form of an internal error chain.
pub(crate) fn diagnostic(error: &anyhow::Error) -> String {
    // A control failure's text is withheld; its category and caller are not.
    let control = crate::router::control_described(error)
        .map(|described| format!(" [{described}]"))
        .unwrap_or_default();
    format!("{error:#}{control}")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusCreateOutcome {
    Created(String),
    Deferred(Duration),
    Uncertain,
}

/// A prompt or final reply read back from an agent's transcript.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct HistoryEntry {
    pub owner: bool,
    pub text: String,
    pub ts_ms: i64,
    pub key: u64,
    /// The agent's text between steps, not a final reply.
    #[serde(default)]
    pub response: bool,
    /// The agent's readable thinking, a response of its own.
    #[serde(default)]
    pub thinking: bool,
    /// A final reply's reference anchor, over all its text before the core
    /// shortened it.
    #[serde(default)]
    pub anchor: Option<String>,
    /// What the message log calls the row of a prompt.
    #[serde(default)]
    pub source: Option<String>,
    /// Who sent a prompt the owner did not: as its text names it in the
    /// worker's history, else as the worker's prompts list it.
    #[serde(default, deserialize_with = "crate::router::receipts::history_origin")]
    pub origin: Option<PromptOrigin>,
    /// A final reply's linked local images and videos, resolved against the
    /// agent's working directory, in order.
    #[serde(skip)]
    pub files: Vec<std::path::PathBuf>,
}

/// Earlier messages of a chat than an app holds, asked for by page.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryPage {
    pub id: u64,
    pub destination: Destination,
    /// Those up to this time.
    pub before_ms: i64,
}

/// Who sent a prompt in the owner's place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptOrigin {
    pub kind: crate::app_wire::OriginKind,
    /// What to call the sender.
    pub name: Option<String>,
    /// The sending agent's conversation.
    pub conversation_key: Option<String>,
    /// For a `person`: what of theirs sent it, as their worker says.
    pub via: Option<crate::app_wire::OriginVia>,
}

/// What separates a received shared project from its sharer in the router's
/// project: each sharer's project is a group of its own, never merged into
/// one of this person's.
const SHARED_PROJECT: char = '\u{e000}';

/// The router's project for an agent another person shares.
pub fn shared_project(person: &str, project: &str) -> String {
    format!("{project}{SHARED_PROJECT}{person}")
}

/// The sharer's project and person, for a [`shared_project`].
pub fn split_shared_project(project: &str) -> Option<(&str, &str)> {
    let (name, person) = project.rsplit_once(SHARED_PROJECT)?;
    vendetta_protocol::valid_person_name(person).then_some((name, person))
}

/// A project's name as people see it: a shared one with its sharer.
pub fn project_label(project: &str) -> std::borrow::Cow<'_, str> {
    match split_shared_project(project) {
        Some((name, person)) => format!("{name} · {person}").into(),
        None => project.into(),
    }
}

/// The project an agent's group is keyed by: its record's id; for another
/// person's shared agent, or from a worker that keeps no records, its
/// project as the router reads it (a [`shared_project`]); and Chats, one
/// project either way, by its name.
pub fn project_key(agent: &crate::router::Agent) -> &str {
    if agent.shared.is_some() || agent.project_id.is_empty() {
        &agent.project
    } else if agent.project_id == vendetta_protocol::rpc::projects::CHATS_ID {
        vendetta_protocol::CHATS
    } else {
        &agent.project_id
    }
}

/// The name a record-keyed group is titled with: its record's, never a
/// terminal session's, which two sessions of one project differ in; from a
/// worker that names no record, its project.
pub fn project_title(agent: &crate::router::Agent) -> &str {
    if agent.project_name.is_empty() {
        &agent.project
    } else {
        &agent.project_name
    }
}

/// One bound agent chat, as the router last read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chat {
    pub destination: Destination,
    pub conversation_key: String,
    /// The process keys the conversation was listed by before it had a
    /// session: links made then open it.
    pub early_keys: Vec<String>,
    /// Its process key named another conversation first: links by it don't
    /// open this one.
    pub process_key_spent: bool,
    /// The worker's muted flag for its agent: messages into the chat notify
    /// no one, but for the agent's alerts.
    pub muted: bool,
    /// The owner keeps the conversation: auto-delete never removes it.
    pub kept: bool,
    /// It goes once idle, stopped first while live.
    pub ephemeral: bool,
    /// When auto-delete will remove the conversation.
    pub deletes_ms: Option<i64>,
    /// The picture drawn for the conversation, a `gen-` blob the worker's
    /// `picture_read` gives.
    pub picture: Option<String>,
    /// The project sandbox its agent runs in.
    pub sandbox: Option<crate::app_wire::AgentSandbox>,
    /// Another worker of the coordinator runs its agent.
    pub worker: Option<crate::app_wire::TopicWorker>,
    /// This worker lists its agent, live or in its history, as its own; false for one
    /// it does not list at all, whose worker is unknown.
    pub local: bool,
    /// The checkout its agent works in.
    pub checkout: Option<crate::app_wire::TopicCheckout>,
    /// The project file that declares its agent.
    pub declared: Option<crate::app_wire::Declared>,
    /// Another person shares it with this one.
    pub shared: Option<crate::app_wire::SharedFrom>,
    /// Who this person shares it with.
    pub shares: Vec<crate::app_wire::ShareTo>,
    /// Its session reloads for the admin's new tools once idle.
    pub reload_pending: bool,
    /// When its native bridge last reported, while it reports no more: its
    /// status is stale since then.
    pub stale_ms: Option<i64>,
    /// While it is at its usage limit: when that resets, where known.
    pub limit_resets_ms: Option<i64>,
    /// While it reads running only for background work its ended turn left:
    /// how many jobs and when the turn ended.
    pub background: Option<vendetta_protocol::agent::BackgroundWork>,
    /// While it runs a turn: when the turn began, the same on every client.
    pub turn_started_ms: Option<i64>,
    /// Its harness's permission mode.
    pub permission_mode: Option<String>,
    /// When a Stop reached its agent, which has not exited since: after
    /// `FORCE_STOP_AFTER_MS`, Force stop.
    pub stopping_ms: Option<i64>,
    /// Its agent runs an older build of its harness than a launch starts
    /// now: Restart moves it.
    pub stale_build: Option<vendetta_protocol::StaleBuild>,
    /// The owner deleted it while its computer was off.
    pub deletion: Option<crate::app_wire::TopicDeletion>,
    /// It is the Master's chat, by the worker's `master` flag.
    pub master: bool,
    /// Its managers' conversations, oldest first, as the worker lists them.
    pub managers: Vec<String>,
    /// Its agent exited and its conversation can't continue: why, as the
    /// refusal of a send to it says.
    pub ended: Option<String>,
    /// Its harness provider ID (`claude`, `codex`, `omp`, …).
    pub provider: String,
}

/// A note between the people of a shared chat, as the sharer's worker lists it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct PersonNote {
    pub id: u64,
    pub at_ms: i64,
    pub from: crate::app_wire::NotePerson,
    pub text: String,
    pub mentions: Vec<crate::app_wire::NotePerson>,
}

impl PersonNote {
    /// Whether a listed note is well formed: bounded text and names.
    pub(crate) fn valid(&self) -> bool {
        let person = |person: &crate::app_wire::NotePerson| {
            vendetta_protocol::valid_person_name(&person.name)
                && vendetta_protocol::sharing::valid_display_name(&person.display_name)
        };
        !self.text.trim().is_empty()
            && self.text.chars().count() <= 4_000
            && person(&self.from)
            && !self.mentions.is_empty()
            && self.mentions.len() <= 16
            && self.mentions.iter().all(person)
    }

    /// Whether it mentions this person, written by someone else.
    pub fn for_me(&self) -> bool {
        !self.from.me && self.mentions.iter().any(|person| person.me)
    }

    /// The note as one plain line for chat platforms.
    pub(crate) fn plain(&self) -> String {
        let names: Vec<&str> = self
            .mentions
            .iter()
            .map(|person| person.display_name.as_str())
            .collect();
        format!(
            "Note from {} to {} (people only, not the agent):\n{}",
            self.from.display_name,
            names.join(", "),
            self.text
        )
    }
}

/// What a platform shows and how the router treats it there: fixed for
/// a transport, read each time the router asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// Whether a refused owner message carries why on itself
    /// (`explain_rejection`), rather than in a notice beside it.
    pub explains_rejections: bool,
    /// Whether the chat shows notices that only report an agent's state
    /// (resumed, unknown, a question only its terminal can answer), which a
    /// client showing that state elsewhere leaves out.
    pub shows_status_notices: bool,
    /// Whether chats sit in a group per project (`create_group`).
    pub groups_projects: bool,
    /// Whether this is the owner's private chat with a topic per conversation,
    /// as Telegram's and the app's are: resets, `/stop`, idle stops, and the
    /// personal hub work there.
    pub owner_chat: bool,
    /// Whether tasks have a screen of their own here, so the Master's
    /// messages leave them out.
    pub shows_tasks: bool,
    /// Whether /delete deletes at once, without the Yes/No confirmation.
    pub deletes_unconfirmed: bool,
    /// Whether this router settles the chooser's deletion requests for
    /// conversations no chat was bound to.
    pub settles_unbound_deletions: bool,
    /// Whether /stop refuses an agent awaiting approval or in an unknown state.
    pub stop_guards_state: bool,
    /// Whether a voice note that could not be heard offers a retry.
    pub retries_voice: bool,
    /// Whether the platform opens chats itself (`opened_for`), in groups of its own: a
    /// chat bound there keeps its group though the router's project list lacks it.
    pub opens_chats: bool,
    /// Whether renaming a topic leaves its place in the owner's list alone.
    /// Where a rename bumps the topic, an exited agent keeps a stale idle title.
    pub silent_renames: bool,
    /// Whether question menus also carry a structured card for native display.
    /// Such a client's composer replies to the card when Other / custom or a
    /// note is pressed, so no reply prompt is posted, and an open card is never
    /// posted again: its pages turn in place.
    pub question_cards: bool,
    /// Whether the worker holds agents' alerts until this transport shows
    /// what they announce, as the app does, whose pushes open its chats.
    pub holds_alerts: bool,
    /// Whether the owner may answer a provider's permission dialog here, with
    /// buttons bound to it, and a dialog its terminal shows that its bridge
    /// did not raise, as a question card: the app's devices, never a chat
    /// service, which is told of such a dialog instead.
    pub approval_buttons: bool,
    /// Whether a secret request's card also carries `secret` for native
    /// display, as the app's does.
    pub secret_cards: bool,
    /// Whether this transport's clients open `vendetta://` references
    /// themselves; for any other the router rewrites them first.
    pub native_references: bool,
    /// Whether a final reply's local videos and audio files attach here;
    /// elsewhere they stay links.
    pub takes_media: bool,
    /// Whether a final reply's linked documents (PDFs, archives, text)
    /// attach here as files; elsewhere they stay links.
    pub takes_files: bool,
    /// Whether a final reply's linked pages attach here, from the pages
    /// folder; elsewhere they stay links.
    pub shows_pages: bool,
    /// Whether progress after an owner prompt starts a new message below it,
    /// rather than editing the one above.
    pub progress_follows_input: bool,
    /// Whether the transport shows earlier conversation from transcripts, because it keeps none.
    pub wants_history: bool,
    /// Whether what this transport shows lives in memory, so a delivery
    /// repeated after the system went down costs nothing kept: the router's
    /// commits before its deliveries are synced after, not waited on
    /// (`writes.rs`). Never
    /// for a platform that keeps messages, whose sends must not repeat.
    pub shows_from_memory: bool,
    /// Whether this router runs away from the worker it calls, as the
    /// coordinator's app does: a file it writes reaches no agent, so photos
    /// go to the worker as bytes, which writes them where its agent reads.
    pub away_from_worker: bool,
    /// Whether the platform itself gives a message again after a restart (`Lost::Here`), so later
    /// ones of its chat wait behind it.
    pub gives_again: bool,
    /// Whether it shows the agents of the worker it calls alone, as a
    /// worker's own app does: chats of other workers' agents stay as they
    /// are, hidden there, and nothing is known of their agents.
    pub own_alone: bool,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            explains_rejections: false,
            shows_status_notices: true,
            groups_projects: false,
            owner_chat: false,
            shows_tasks: false,
            deletes_unconfirmed: false,
            settles_unbound_deletions: false,
            stop_guards_state: true,
            retries_voice: false,
            opens_chats: false,
            silent_renames: false,
            question_cards: false,
            holds_alerts: false,
            approval_buttons: false,
            secret_cards: false,
            native_references: false,
            takes_media: false,
            takes_files: false,
            shows_pages: false,
            progress_follows_input: false,
            wants_history: false,
            shows_from_memory: false,
            away_from_worker: false,
            gives_again: false,
            own_alone: false,
        }
    }
}

/// What became of the words of a message that never reached its agent.
pub enum Lost {
    /// Nobody has them any more.
    Gone,
    /// Its device sends it again, under the same id.
    Asked,
    /// The message as it was.
    Here(Box<Incoming>),
}

pub trait Transport: Send {
    /// What this platform shows and how the router treats it there.
    fn capabilities(&self) -> Capabilities;
    fn platform(&self) -> &str;
    fn account(&self) -> &str;
    fn owner(&self) -> &str;
    fn bot_username(&self) -> Option<&str> {
        None
    }
    fn poll(
        &mut self,
        offset: Option<i64>,
        destinations: &[Destination],
        history: &[HistoryCursor],
    ) -> Result<Vec<Incoming>>;
    /// A transport whose poll blocks returns early, with no updates, once
    /// core events are waiting in `inbox`.
    fn set_inbox(&mut self, _inbox: Arc<inbox::Inbox>) {}
    /// Optional best-effort outcome display; callers must not replay on failure.
    fn acknowledge_input(
        &mut self,
        _destination: &Destination,
        _message_id: &str,
        _outcome: InputOutcome,
    ) -> Result<()> {
        anyhow::bail!("Input acknowledgement is not supported by this transport")
    }
    /// Adds why the owner's message was refused to its rejected outcome.
    /// Best effort, never replayed.
    fn explain_rejection(
        &mut self,
        _destination: &Destination,
        _message_id: &str,
        _reason: &str,
    ) -> Result<()> {
        anyhow::bail!("Rejection reasons are not supported by this transport")
    }
    /// Shows an accepted prompt's delivery on the owner's message, or clears
    /// it with `None`; false when the transport shows none, and for `None` on
    /// a message it shows as settled. Best effort, never replayed.
    fn input_delivery(
        &mut self,
        _destination: &Destination,
        _message_id: &str,
        _delivery: Option<app_wire::Receipt>,
    ) -> Result<bool> {
        Ok(false)
    }
    /// Offers Cancel on the owner's waiting message, which the router can
    /// still keep from the agent; a delivery other than waiting ends it.
    /// True when shown.
    fn input_cancellable(&mut self, _destination: &Destination, _message_id: &str) -> Result<bool> {
        Ok(false)
    }
    /// The messages not saved by their worker yet, by sequence, before each poll: a platform that
    /// gives them again keeps them.
    fn keep(&mut self, _owed: &[i64]) {}
    /// The owner's message `request` never reached its agent, and only its platform or device still
    /// has the words. An error: it can't tell now, and is asked again.
    fn input_lost(
        &mut self,
        _destination: &Destination,
        _message_id: &str,
        _request: &str,
    ) -> Result<Lost> {
        Ok(Lost::Gone)
    }
    /// Which row of the message log the owner's message is, none for one it never had.
    fn input_row(
        &mut self,
        _destination: &Destination,
        _message_id: &str,
        _row: Option<&vendetta_protocol::rpc::conversation::GivenRow>,
    ) -> Result<()> {
        Ok(())
    }
    /// Shows on the owner's waiting message what it waits for, in words, until
    /// its delivery is next told. True when shown.
    fn input_waits(
        &mut self,
        _destination: &Destination,
        _message_id: &str,
        _why: &str,
    ) -> Result<bool> {
        Ok(false)
    }
    /// Initial history boundary for a newly created topic, saved with its binding.
    fn created_cursor(&self, destination: &Destination) -> Option<HistoryCursor>;
    /// A web link that opens `page` of the pages folder in this transport's own
    /// client, which reads one kept elsewhere again there.
    fn page_link(&self, _page: &str) -> Option<String> {
        None
    }
    /// What a deletion's question calls a chat.
    fn topic_word(&self) -> &'static str {
        "topic"
    }
    /// A group for `project`, the key the router keeps it by
    /// ([`project_key`]), named `name` for people.
    fn create_group(&mut self, project: &str, name: &str) -> Result<String>;
    /// Keeps an existing group in place: named `name`, its project's as
    /// people see it, when `rename` (checked once per record, and again after
    /// its project's record was renamed), and first among the groups when
    /// `first` (Chats). Each call is bounded and never replayed in the same run.
    fn arrange_group(
        &mut self,
        _group: &str,
        _name: &str,
        _rename: bool,
        _first: bool,
    ) -> Result<()> {
        Ok(())
    }
    /// Moves the chats of group `from` into group `into`: those whose
    /// threads `threads` lists, or with `None` every one, and then removes
    /// `from`. Moving chats already moved, or from a group already gone,
    /// changes nothing. False where chats cannot move between groups.
    fn move_chats(
        &mut self,
        _from: &str,
        _into: &str,
        _threads: Option<&[String]>,
    ) -> Result<bool> {
        Ok(false)
    }
    /// Puts a conversation first in its group: the Master's in Chats.
    fn place_first(&mut self, _destination: &Destination) -> Result<()> {
        Ok(())
    }
    /// A chat the platform opened for this agent before it started, as the
    /// app opens a new agent's chat on Create: matched by the chat's id, which
    /// the agent carries.
    fn opened_for(&mut self, _agent: &crate::router::Agent) -> Opened {
        Opened::None
    }
    fn create(&mut self, name: &str, group: Option<&str>) -> Result<Destination>;
    /// [`Transport::create`] for `agent`'s chat: a platform that shows teams
    /// places it with its listed managers and muted flag from the start.
    fn create_for(
        &mut self,
        name: &str,
        group: Option<&str>,
        _agent: &crate::router::Agent,
    ) -> Result<Destination> {
        self.create(name, group)
    }
    /// Errors guarantee that no rename mutation was attempted.
    fn rename(&mut self, destination: &Destination, name: &str) -> Result<RenameOutcome>;
    /// Read-only confirmation; unsupported platforms return false.
    fn confirm_rename(&mut self, destination: &Destination, name: &str) -> Result<bool>;
    /// The owner's chat outside every agent's, where what belongs to no chat
    /// here goes.
    fn root_chat(&self) -> Option<Destination> {
        None
    }
    /// Whether a message this transport sent still shows, where it can tell:
    /// `Some(false)` for one it no longer holds, as the app's chats after a
    /// restart; `None` when it cannot know, as a chat service's.
    fn shows_message(&self, _destination: &Destination, _id: &str) -> Option<bool> {
        None
    }
    /// Whether the chat still shows any message this transport sent it, as
    /// [`Transport::shows_message`] tells of one.
    fn shows_any(&self, _destination: &Destination) -> Option<bool> {
        None
    }
    /// Whether a message this transport sent is still its chat's newest;
    /// `None` when it cannot tell.
    fn is_newest(&self, _destination: &Destination, _id: &str) -> Option<bool> {
        None
    }
    /// Shows the chat's Progress above its composer, or none, where the
    /// transport has a strip.
    fn show_progress(
        &mut self,
        _destination: &Destination,
        _progress: Option<&app_wire::Progress>,
    ) {
    }
    /// A Progress card: `text` is its plain list, `markdown` the card as chat
    /// services show it.
    fn render_progress_card(
        &self,
        _progress: &app_wire::Progress,
        _text: &str,
        markdown: &str,
    ) -> Result<Vec<Rendered>> {
        self.render(markdown, Format::Markdown)
    }
    /// A Progress update, as its plain line `text`.
    fn render_progress_update(
        &self,
        _update: &app_wire::ProgressUpdate,
        text: &str,
    ) -> Result<Rendered> {
        self.render(text, Format::Plain)?
            .into_iter()
            .next()
            .context("Empty Progress update")
    }
    /// How native status is drawn, where `status_root` is set.
    fn status_drawing(&self) -> Option<Arc<dyn StatusDrawing>> {
        None
    }
    /// Optional native status presentation. Ordinary transports retain topic titles.
    fn status_root(&self) -> Option<Destination> {
        None
    }
    fn status_link(&self, _destination: &Destination, _message_id: Option<&str>) -> Option<String> {
        None
    }
    /// Errors guarantee no message creation was attempted.
    fn create_status(
        &mut self,
        _destination: &Destination,
        _message: &Rendered,
    ) -> Result<StatusCreateOutcome> {
        anyhow::bail!("Native status presentation is not supported by this transport")
    }
    /// Read and reconcile the owned display; false means confirmed message absence.
    fn reconcile_status(
        &mut self,
        _destination: &Destination,
        _message_id: &str,
        _message: &Rendered,
    ) -> Result<bool> {
        anyhow::bail!("Native status presentation is not supported by this transport")
    }
    fn delete_topic(&mut self, destination: &Destination) -> Result<()>;
    /// The router's bound agent chats, after each change: the conversation
    /// each shows, whether its agent is muted, and whether it is kept from
    /// auto-delete or when that deletes it.
    fn set_chats(&mut self, _chats: &[Chat]) {}
    /// While set, what is sent goes without a sound, as into a muted chat:
    /// the router sets it around every turn's progress and a quiet turn's
    /// final reply.
    fn set_quiet(&mut self, _quiet: bool) {}
    /// While set, with `set_quiet`, the quiet turn's final reply answers a
    /// team update: routine, which clients fold with it. A quiet schedule's
    /// is not.
    fn set_routine(&mut self, _routine: bool) {}
    /// While set, what is sent is a reply its agent flagged for the owner: it
    /// rings where other replies arrive silently.
    fn set_flagged(&mut self, _flagged: bool) {}
    /// While set, what is sent sounds even in a muted chat: the router sets it
    /// around an approval's notice and card, which only the owner answers.
    fn set_alerting(&mut self, _alerting: bool) {}
    /// While set, what is sent is a worker's note: a quiet line, never counted
    /// unread. The router sets it, with `set_quiet`, around each agent note.
    fn set_note(&mut self, _note: bool) {}
    fn render(&self, text: &str, format: Format) -> Result<Vec<Rendered>>;
    /// An agent's final reply, with the anchor its references name it by.
    fn render_final(&self, text: &str, _anchor: &str) -> Result<Vec<Rendered>> {
        self.render(text, Format::Markdown)
    }
    fn render_progress(&self, text: &str) -> Result<Rendered>;
    /// A running turn with the code changes its tool lines name (`edits`, each
    /// ending its line in a mark) and the page of its full changes. Only the
    /// app draws them: the others show the text.
    fn render_progress_edits(
        &self,
        text: &str,
        _edits: &[app_wire::LiveEdit],
        _link: Option<&str>,
    ) -> Result<Rendered> {
        self.render_progress(text)
    }
    fn render_styled(&self, text: &StyledText) -> Result<Vec<Rendered>> {
        self.render(&text.text, Format::Plain)
    }
    fn render_progress_footer(&self, text: &str, footer: &StyledText) -> Result<Vec<Rendered>> {
        let limit = if footer.units <= 4000 {
            4000usize.saturating_sub(footer.units + 2)
        } else {
            4000
        };
        let text = utf16_tail(text, limit);
        let separator = if text.is_empty() { "" } else { "\n\n" };
        self.render(&format!("{text}{separator}{}", footer.text), Format::Plain)
    }
    fn send(&mut self, destination: &Destination, message: &Rendered) -> Result<()>;
    fn send_tracked(&mut self, destination: &Destination, message: &Rendered) -> Result<String>;
    fn edit(
        &mut self,
        destination: &Destination,
        message_id: &str,
        message: &Rendered,
    ) -> Result<()>;
    fn clear_keyboard(&mut self, destination: &Destination, message_id: &str) -> Result<()>;
    /// Takes a question's or approval's buttons away where it can no longer
    /// be answered from them, saying how it still can be, or why not.
    fn clear_unanswerable(
        &mut self,
        destination: &Destination,
        message_id: &str,
        _answerable: app_wire::Answerable,
    ) -> Result<()> {
        self.clear_keyboard(destination, message_id)
    }
    /// Takes a permission dialog's buttons away and shows how it ended where
    /// they were, and, when it ended unanswered, how it still can be answered.
    fn settle_approval(
        &mut self,
        destination: &Destination,
        message_id: &str,
        _decision: app_wire::ApprovalDecision,
        _answerable: Option<app_wire::Answerable>,
    ) -> Result<()> {
        self.clear_keyboard(destination, message_id)
    }
    fn download(&mut self, photo: &RemotePhoto) -> Result<vendetta_media::Image>;
    /// Return original bytes only; metadata is untrusted and errors must be sanitized.
    fn download_document(&mut self, _document: &RemoteDocument) -> Result<Vec<u8>> {
        anyhow::bail!("Document downloads are not supported by this transport")
    }
    /// The kept file of an owner's upload (`RemoteDocument::kept`).
    fn kept_file(&mut self, _document: &RemoteDocument) -> Result<std::path::PathBuf> {
        anyhow::bail!("Videos are not supported by this transport")
    }
    /// Errors are displayed to the owner: return sanitized diagnostics only,
    /// never credential URLs, file identifiers, response bodies, or audio content.
    fn download_voice(&mut self, voice: &RemoteVoice) -> Result<vendetta_transcription::Audio>;
    /// The `voices` of the owner's message are kept, over restarts and whatever else needs room,
    /// until [`Self::let_go_recordings`]. A transport whose recordings lie elsewhere does nothing.
    fn keep_recordings(&mut self, _message_id: &str, _voices: &[String]) {}
    fn let_go_recordings(&mut self, _message_id: &str) {}
    /// The messages whose recordings are kept so.
    fn kept_recordings(&mut self) -> Vec<String> {
        Vec::new()
    }
    fn send_image(
        &mut self,
        destination: &Destination,
        image: &vendetta_media::Image,
        caption: Option<&str>,
    ) -> Result<()>;
    /// A router tick begins: budgets that bound one tick's work start over.
    fn new_tick(&mut self) {}
    /// Maximum document size this transport accepts (`None` if it takes none).
    fn max_file_bytes(&self) -> Option<u64> {
        None
    }
    /// Existing decision for `(destination, anchor, path)`, if already decided.
    fn media_decision(
        &mut self,
        _destination: &Destination,
        _anchor: &str,
        _path: &std::path::Path,
    ) -> Option<std::result::Result<app_wire::BlobRef, vendetta_media::video::Refusal>> {
        None
    }
    /// Keeps a final reply's linked video, audio file, or document (`kind` by its link),
    /// the same copy each time for that reply (`anchor`) and file; a refusal
    /// is told beside the reply.
    fn pin_media(
        &mut self,
        _destination: &Destination,
        _anchor: &str,
        _kind: vendetta_media::video::Linked,
        _path: &std::path::Path,
    ) -> std::result::Result<app_wire::BlobRef, vendetta_media::video::Refusal> {
        Err(vendetta_media::video::Refusal::Unsupported)
    }
    /// Keeps a final reply's linked video, audio file, or document already fetched
    /// to `source`, recording the decision and file name under `path`.
    fn pin_staged_media(
        &mut self,
        _destination: &Destination,
        _anchor: &str,
        _kind: vendetta_media::video::Linked,
        _path: &std::path::Path,
        _source: StagedTemp,
    ) -> std::result::Result<app_wire::BlobRef, vendetta_media::video::Refusal> {
        Err(vendetta_media::video::Refusal::Unsupported)
    }
    /// Records a refusal discovered before staging (for example on the agent's worker).
    fn record_media_refusal(
        &mut self,
        _destination: &Destination,
        _anchor: &str,
        _path: &std::path::Path,
        _refusal: vendetta_media::video::Refusal,
    ) {
    }
    /// Matches a reply's subtitle files (resolved, with their link's text) to
    /// its videos (resolved, with their place in `attached` when kept), keeps
    /// them, and lists every kept video's tracks on its blob; each file that
    /// stays a link gives a line. Decided once per reply.
    fn attach_tracks(
        &mut self,
        _destination: &Destination,
        _anchor: &str,
        _videos: &[(std::path::PathBuf, Option<usize>)],
        _attached: &mut [Attached],
        _subtitles: &[(std::path::PathBuf, String)],
    ) -> Vec<String> {
        Vec::new()
    }
    /// As [`Self::attach_tracks`], with optional local staged paths for remote subtitles.
    fn attach_staged_tracks(
        &mut self,
        destination: &Destination,
        anchor: &str,
        videos: &[(std::path::PathBuf, Option<usize>)],
        attached: &mut [Attached],
        subtitles: &[(std::path::PathBuf, String, Option<StagedTemp>)],
    ) -> Vec<String> {
        let plain: Vec<(std::path::PathBuf, String)> = subtitles
            .iter()
            .map(|(path, label, _)| (path.clone(), label.clone()))
            .collect();
        self.attach_tracks(destination, anchor, videos, attached, &plain)
    }
    /// Existing subtitle decision for `(destination, anchor, path)`, if already decided.
    fn track_decided(
        &self,
        _destination: &Destination,
        _anchor: &str,
        _videos: &[(std::path::PathBuf, Option<usize>)],
        _path: &std::path::Path,
    ) -> bool {
        false
    }
    /// Shows a video, audio file, or document `pin_media` kept, after its reply's text,
    /// with its link's text; `notify` false arrives without a sound.
    fn send_media(
        &mut self,
        _destination: &Destination,
        _anchor: &str,
        _media: &Attached,
    ) -> Result<()> {
        anyhow::bail!("Videos and audio are not supported by this transport")
    }
    fn answer_callback(&mut self, id: &str, text: &str) -> Result<()>;
    /// The answer to a press that did nothing, or whose outcome is unknown.
    fn answer_callback_refusal(&mut self, id: &str, text: &str) -> Result<()> {
        self.answer_callback(id, text)
    }
    /// Read-only native dashboard drill-downs; never authorize agent mutations.
    fn is_private_view(&self, _callback_id: &str) -> bool {
        false
    }
    fn answer_view(&mut self, _id: &str, _message: &Rendered) -> Result<()> {
        anyhow::bail!("Private dashboard views are not supported by this transport")
    }
    fn request_reply(&mut self, destination: &Destination, text: &str) -> Result<String>;
    /// Shows a confirmed voice transcription on the owner's own voice message.
    /// False means the transport has no place for it and the router sends a notice.
    fn show_transcription(
        &mut self,
        _destination: &Destination,
        _message_id: &str,
        _text: &str,
    ) -> Result<bool> {
        Ok(false)
    }
    /// Shows a marked send's transcripts (by mark; `None` for its own text)
    /// on the owner's message, with its content key, once it went.
    fn show_spoken(
        &mut self,
        _destination: &Destination,
        _message_id: &str,
        _transcripts: &[(Option<u32>, String)],
        _key: &str,
    ) -> Result<bool> {
        Ok(false)
    }
    /// Tells the transport whether voice can be transcribed.
    fn offer_transcription(&mut self, _available: bool) {}
    /// The most of a running turn one progress message shows, in UTF-16 units.
    /// `Some` continues a turn that outgrows it in a new message below, leaving
    /// the full one as it was; `None` shows the newest text in one message.
    fn progress_pages(&self) -> Option<usize> {
        None
    }
    /// A note between the people of a shared chat (`live` when written since
    /// this plugin started, else read back). Chat platforms post a live one as
    /// plain text; nothing reaches the agent.
    fn show_person_note(
        &mut self,
        destination: &Destination,
        note: &PersonNote,
        live: bool,
    ) -> Result<()> {
        if !live {
            return Ok(());
        }
        for part in self.render(&note.plain(), Format::Plain)? {
            self.send(destination, &part)?;
        }
        Ok(())
    }
    /// Best-effort display of earlier prompts and replies; never input, never replayed.
    fn show_history(
        &mut self,
        _destination: &Destination,
        _entries: &[HistoryEntry],
    ) -> Result<()> {
        Ok(())
    }
    /// The newest prompts of a chat whose history shows, as its agent takes them, the replies
    /// `before` the oldest of them, and more before those if it `goes_on`. Whether the chat
    /// showed the oldest prompt or one of those replies already: no prompt between is missing.
    fn show_prompts(
        &mut self,
        destination: &Destination,
        _before: &[HistoryEntry],
        entries: &[HistoryEntry],
        _goes_on: bool,
    ) -> Result<bool> {
        self.show_history(destination, entries)?;
        Ok(true)
    }
    /// The transcript record the reply sent next was read from, or none.
    fn set_record(&mut self, _record: Option<vendetta_protocol::relayed::Record>) {}
    /// A chat's history could not be read (`failed`), or it has none to read: the app
    /// says so in the chat and offers Retry.
    fn history_failed(&mut self, _destination: &Destination, _failed: bool) {}
    /// A chat's history was read and shows.
    fn history_read(&mut self, _destination: &Destination) {}
    /// Whether a chat's transcript goes back further than the history shown next.
    fn history_goes_on(&mut self, _destination: &Destination, _goes_on: bool) {}
    /// The chats whose owner asked to read their history again now.
    fn take_history_retries(&mut self) -> Vec<Destination> {
        Vec::new()
    }
    /// A chat's history is being read.
    fn history_reading(&mut self, _destination: &Destination) {}
    /// Something may have been missed in a chat: its history is to be read again.
    fn history_lacking(&mut self, _destination: &Destination) {}
    /// Until when a chat shows everything, by its conversation's history entry (`updated_ms`),
    /// as an earlier router left it; none for one whose history was not read.
    fn holds_history(&self, _destination: &Destination) -> Option<i64> {
        None
    }
    /// A chat shows everything until `ms`.
    fn history_whole(&mut self, _destination: &Destination, _ms: i64) {}
    /// What was recorded before then, a chat showed: no more is read back than from there.
    fn history_since(&self, _destination: &Destination) -> Option<i64> {
        None
    }
    /// The chats whose history is still to be read, once as a router starts: no other has any.
    fn histories_waiting(&mut self, _waiting: &std::collections::HashSet<Destination>) {}
    /// A chat's conversation is in no worker's history any more.
    fn history_missing(&mut self, _destination: &Destination) {}
    /// Chats that named no computer have their names now, and those `joined` went into others:
    /// `bound` is what every chat is of.
    fn chats_named(
        &mut self,
        _bound: &[crate::router::names::Bound],
        _joined: Vec<crate::router::names::Joined>,
    ) -> Result<()> {
        Ok(())
    }
    /// The agents just listed, once a tick, after each got its chat.
    fn agents_listed(&mut self, _agents: &[crate::router::Agent]) {}
    /// The chats still without their history that an app opened, the latest first.
    fn opened_histories(&mut self) -> Vec<Destination> {
        Vec::new()
    }
    /// Whether the chat has a reply the owner has not read, or a message of
    /// theirs that waits to be sent, where that is known.
    fn owner_not_done(&self, _destination: &Destination) -> bool {
        false
    }
    /// The chats without their history, the last active first, and how many of them are to be
    /// read soon: those with something the owner may have missed.
    fn unread_histories(&self) -> (Vec<Destination>, usize) {
        (Vec::new(), 0)
    }
    /// The pages of earlier messages an app waits for, each until `show_page` took it.
    fn wanted_pages(&mut self) -> Vec<HistoryPage> {
        Vec::new()
    }
    /// A wanted page's entries; none left when `goes_on` is false.
    fn show_page(
        &mut self,
        _page: &HistoryPage,
        _entries: &[HistoryEntry],
        _goes_on: bool,
    ) -> Result<()> {
        Ok(())
    }
    /// Live display of a running agent's tool calls in flight, oldest first.
    fn show_tools(&mut self, _destination: &Destination, _tools: &[app_wire::ToolCall]) {}
    /// Live display of an agent's subagents its harness lists as working,
    /// whatever its state.
    fn show_subagents(&mut self, _destination: &Destination, _subagents: &[app_wire::Subagent]) {}
    /// An agent's timer started: a countdown to alert `id`, in `destination`
    /// or, without one, the root chat, where `origin` names the plugin or
    /// process that set it. Best effort and never retried, as are `alert` and
    /// `timer_cancelled`; only the app shows them.
    fn timer_started(
        &mut self,
        _destination: Option<&Destination>,
        _id: u64,
        _text: &str,
        _ends_ms: i64,
        _sound: app_wire::AlertSound,
        _origin: Option<&app_wire::Origin>,
    ) -> Result<()> {
        Ok(())
    }
    /// An agent's alert `id` came due: a message that sounds, its timer's
    /// message when it has one.
    fn alert(
        &mut self,
        _destination: Option<&Destination>,
        _id: u64,
        _text: &str,
        _sound: app_wire::AlertSound,
        _origin: Option<&app_wire::Origin>,
    ) -> Result<()> {
        Ok(())
    }
    /// An agent's alert `id` was cancelled: its timer stops without a sound.
    fn timer_cancelled(&mut self, _destination: Option<&Destination>, _id: u64) -> Result<()> {
        Ok(())
    }
    /// Every Live Activity the worker lists, each with its chat. Only the app
    /// shows them.
    fn live_activities(&mut self, _activities: &[(router::LiveListed, Option<Destination>)]) {}
    /// The Overview's live lanes, for the status Live Activity.
    fn live_status(&mut self, _source: &router::StatusSource) {}
}

/// `N` bytes from the kernel's random source.
pub fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut bytes)?;
    Ok(bytes)
}

/// Where agents save pages for the app, as Vendetta's page skill tells them.
pub fn pages_directory() -> std::path::PathBuf {
    vendetta_protocol_rt::state_directory().join("pages")
}

#[cfg(test)]
mod tests;

/// What [`Transport::opened_for`] says of an agent the router would give a chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opened {
    /// No chat was opened for it: the router makes one.
    None,
    /// Its chat: the router binds the agent there.
    Bind(Destination),
    /// The chat another process was started for, which this agent, begun by that process,
    /// carries the id of too: the router binds it there only once `started` is gone.
    BindAfter {
        destination: Destination,
        started: String,
    },
    /// Perhaps that of a chat whose launch has not named its process yet: the router gives it
    /// none until it is asked again.
    Unsure,
    /// The chat the platform still holds for this conversation from before the
    /// router's state named it (that state was reset): the router binds the
    /// agent there rather than making a second, its replies from now on.
    Adopt(Destination),
}
