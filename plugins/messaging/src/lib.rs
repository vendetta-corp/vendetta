//! Telegram and Discord messaging for Muxscope agents. The plugin reaches the
//! core only through its control socket.

mod apns;
mod app;
mod app_devices;
mod app_media;
mod app_server;
mod app_upload;
mod app_web;
mod app_wire;
mod backend;
pub mod config;
mod discord;
mod discord_components;
mod inbox;
mod live_activity;
mod marks;
mod media_store;
mod narration;
mod page_marks;
mod spoken;
use inbox::Inbox;
mod photo_cache;
mod presentation;
mod questions;
mod references;
mod replies;
pub mod router;
pub mod service;
mod telegram;
mod web_push;

use muxscope_credentials::TokenSource;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

/// How often a running messaging plugin asks its worker again whether it can
/// transcribe and narrate: a person's voice comes from the admin, over a link
/// that may come and go.
pub(crate) const VOICE_RECHECK: Duration = Duration::from_secs(10);

const QUESTION_REPLY_PREFIX: &str = "Muxscope question reply:\n";
const QUESTION_PREFIX: &str = "Muxscope question:\n";

/// Literal text with explicit UTF-16 bold ranges, never parsed as user Markdown.
#[derive(Default)]
pub(crate) struct StyledText {
    text: String,
    bold: Vec<(usize, usize)>,
    units: usize,
    /// The same todo list as data, for transports that draw it natively.
    plan: Option<app_wire::Plan>,
}

impl StyledText {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.units += text.encode_utf16().count();
    }

    fn push_bold(&mut self, text: &str) {
        let start = self.units;
        self.push(text);
        if self.units > start {
            self.bold.push((start, self.units));
        }
    }
}

/// The newest `limit` UTF-16 units of live text. A cut starts at a nearby line,
/// else word, boundary behind an ellipsis line, and keeps a quote's marker and
/// a thinking response's.
fn utf16_tail(text: &str, limit: usize) -> std::borrow::Cow<'_, str> {
    use muxscope_protocol::THINKING;
    const MARK: &str = "…\n";
    const QUOTE: &str = "> ";
    if text.encode_utf16().count() <= limit {
        return text.into();
    }
    // Reserve room for every marker so the result never exceeds `limit`.
    let thinking_units = if text.contains(THINKING) { 2 } else { 0 };
    let budget = limit.saturating_sub(MARK.encode_utf16().count() + QUOTE.len() + thinking_units);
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
    let line_start = text[..start].rfind('\n').map_or(0, |index| index + 1);
    let quoted = start > line_start && text[line_start..].starts_with(QUOTE);
    // A cut at or inside a thinking response keeps it marked, ahead of the ellipsis.
    let thinking =
        text[start..].starts_with(THINKING) || muxscope_protocol::inside_thinking(text, start);
    if text[start..].starts_with(THINKING) {
        start += THINKING.len_utf8();
    }
    format!(
        "{}{MARK}{}{}",
        if thinking { "\u{2029}\u{FDD0}" } else { "" },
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

pub(crate) const MAX_DOCUMENT_BYTES: usize = 20 * 1024 * 1024;

/// The plugin-owned `[plugins.messaging]` table. `command` and `enabled` are
/// recognized by the core's supervisor.
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub telegram: Option<TelegramSettings>,
    pub discord: Option<DiscordSettings>,
    pub app: Option<AppSettings>,
    pub(crate) progress: muxscope_protocol::ProgressContent,
    pub(crate) narration: NarrationSettings,
    pub idle_timeout: IdleTimeoutSettings,
    pub voice: VoiceSettings,
    command: serde::de::IgnoredAny,
    enabled: serde::de::IgnoredAny,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IdleTimeoutSettings {
    pub enabled: bool,
    pub timeout_secs: u64,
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
    fn validate(&self) -> Result<()> {
        ensure!(
            self.timeout_secs > 0 && self.timeout_secs <= (i64::MAX as u64) / 1000,
            "plugins.messaging.idle_timeout.timeout_secs must be positive and fit a millisecond timestamp"
        );
        Ok(())
    }
}

/// `[plugins.messaging.narration]`: how the app's replies are read aloud with
/// the speech service's voice.
#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct NarrationSettings {
    /// A small model that first turns each reply into something made for listening.
    pub rewrite: Option<crate::narration::RewriteSettings>,
}

/// A voice note too large for its transport to fetch: no retry fetches it.
#[derive(Debug)]
pub(crate) struct OversizedVoice(pub String);

impl std::fmt::Display for OversizedVoice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for OversizedVoice {}

pub(crate) fn oversized_voice(error: &anyhow::Error) -> bool {
    error.downcast_ref::<OversizedVoice>().is_some()
}

/// `[plugins.messaging.voice]`: owner voice on every transport.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceSettings {
    /// The most of one voice note, or of all a send's voice together, that is
    /// transcribed. Apps stop recording there; a longer note is cut.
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

    fn validate(&self) -> Result<()> {
        ensure!(
            (Self::MIN_SECONDS..=Self::MAX_SECONDS).contains(&self.max_seconds),
            "plugins.messaging.voice.max_seconds must be between {} and {}",
            Self::MIN_SECONDS,
            Self::MAX_SECONDS
        );
        Ok(())
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelegramSettings {
    pub owner_id: i64,
    pub token: TokenSource,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscordSettings {
    pub owner_id: String,
    pub guild_id: String,
    pub category_id: String,
    pub channel_id: String,
    pub token: TokenSource,
}

/// `[plugins.messaging.app]`: the native app endpoint on a loopback address.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppSettings {
    #[serde(default = "app_listen")]
    pub listen: std::net::SocketAddr,
    /// The private `wss://` URL devices use, shown when pairing.
    pub public_url: String,
    pub apns: Option<apns::ApnsSettings>,
    /// Web Push for browsers that subscribe; on by default.
    #[serde(default)]
    pub web_push: web_push::WebPushSettings,
    /// The built web client's folder, served on the same port. Without it, the
    /// default install location is served when it holds a built client.
    pub web: Option<std::path::PathBuf>,
}

fn app_listen() -> std::net::SocketAddr {
    ([127, 0, 0, 1], 8743).into()
}

impl Settings {
    pub(crate) fn enabled(&self) -> bool {
        self.telegram.is_some() || self.discord.is_some() || self.app.is_some()
    }
}

pub fn validate(settings: &Settings, master: &muxscope_protocol::Master) -> Result<()> {
    master.validate()?;
    settings.idle_timeout.validate()?;
    settings.voice.validate()?;
    if let Some(rewrite) = &settings.narration.rewrite {
        crate::narration::validate_rewrite(rewrite)
            .context("plugins.messaging.narration.rewrite")?;
    }
    if let Some(telegram) = &settings.telegram {
        ensure!(
            telegram.owner_id > 0,
            "plugins.messaging.telegram.owner_id must be positive"
        );
        telegram.token.validate()?;
    }
    if let Some(discord) = &settings.discord {
        for (field, value) in [
            ("owner_id", &discord.owner_id),
            ("guild_id", &discord.guild_id),
            ("category_id", &discord.category_id),
            ("channel_id", &discord.channel_id),
        ] {
            ensure!(
                value
                    .parse::<u64>()
                    .is_ok_and(|id| id > 0 && id.to_string() == *value),
                "plugins.messaging.discord.{field} must be a canonical positive Discord ID string"
            );
        }
        ensure!(
            discord.category_id != discord.channel_id,
            "plugins.messaging.discord.category_id and channel_id must be distinct"
        );
        discord.token.validate()?;
    }
    if let Some(app) = &settings.app {
        ensure!(
            app.listen.ip().is_loopback(),
            "plugins.messaging.app.listen must be a loopback address; publish it privately with a proxy"
        );
        ensure!(
            app.public_url.starts_with("wss://")
                && app.public_url.len() <= 512
                && !app.public_url.contains(char::is_whitespace),
            "plugins.messaging.app.public_url must be a wss:// URL"
        );
        if let Some(apns) = &app.apns {
            apns::validate(apns)?;
        }
        web_push::validate(&app.web_push)?;
    }
    Ok(())
}

/// Offline management of paired app devices.
pub mod app_pairing {
    use anyhow::Result;
    use serde_json::{Value, json};
    use std::path::Path;

    /// Start a pairing and return its one-time code.
    pub fn begin(directory: &Path) -> Result<String> {
        crate::app_devices::store_for(directory).begin_pairing()
    }

    pub fn ttl_minutes() -> u64 {
        crate::app_devices::PAIRING_TTL.as_secs() / 60
    }

    pub fn devices(directory: &Path) -> Result<Value> {
        let devices = crate::app_devices::store_for(directory).read()?;
        Ok(Value::Array(
            devices
                .devices
                .iter()
                .map(|device| {
                    json!({
                        "id": device.id, "name": device.name, "created_ms": device.created_ms,
                        "last_seen_ms": device.last_seen_ms, "push": device.push.is_some(),
                    })
                })
                .collect(),
        ))
    }

    pub fn revoke(directory: &Path, id: &str) -> Result<bool> {
        crate::app_devices::store_for(directory).revoke(id)
    }
}

pub(crate) use muxscope_protocol::Destination;

/// A consumed platform message ID, never message contents or a transient callback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HistoryCursor {
    pub destination: Destination,
    pub message_id: u64,
}

#[derive(Clone)]
pub(crate) struct Incoming {
    pub sequence: i64,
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
    pub callback: Option<Callback>,
    /// Authorized Telegram album identity, retained even when its media is malformed.
    pub media_group_id: Option<String>,
    pub album_invalid: bool,
    /// Additional members in message order; only populated after quiet collection.
    pub album: Vec<Incoming>,
    pub album_target: Option<(String, String)>,
    /// How many members the album has, on each member, when the transport
    /// sends an album whole (the app): it goes once all are in, without the
    /// quiet wait for members still arriving.
    pub album_size: Option<usize>,
    /// The owner's marks on media, checked, for the block the prompt carries
    /// after the text, with any spoken notes still to transcribe; the photos
    /// are their pictures. Set by the app only.
    pub marks: Option<marks::Pending>,
    /// The voice notes this input carries and replies to, once transcribed
    /// off the router thread; it then comes through again with them.
    pub heard_voice: Option<HeardVoice>,
    /// The exact agent (ID, process, conversation) a voice Retry is bound to:
    /// the input is refused if the chat's agent is now another.
    pub expected_agent: Option<(String, String, String)>,
}

impl Incoming {
    /// Input to this destination carrying nothing yet, and not authorized:
    /// the adapter sets what it verified.
    pub(crate) fn new(destination: Destination) -> Self {
        Self {
            sequence: 0,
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
            reply_photo: None,
            reply_document: None,
            reply_text: None,
            callback: None,
            media_group_id: None,
            album_invalid: false,
            album: Vec::new(),
            album_target: None,
            album_size: None,
            marks: None,
            heard_voice: None,
            expected_agent: None,
        }
    }
}

/// A voice note and the voice notes it replies to, transcribed, and the
/// agent they were heard for.
#[derive(Clone)]
pub(crate) struct HeardVoice {
    /// The exact agent (ID, process, conversation) when the audio went out.
    pub agent: (String, String, String),
    /// The input's own voice note.
    pub voice: Option<spoken::Said>,
    /// Replied-to voice notes, by album member (0 is the input itself).
    pub replies: Vec<(usize, spoken::Said)>,
}

#[derive(Clone)]
pub(crate) struct RemotePhoto {
    pub id: String,
    pub unique_id: String,
    pub size: Option<u64>,
}

#[derive(Clone)]
pub(crate) struct ReplyPhoto {
    pub photo: RemotePhoto,
    pub caption: Option<String>,
}

#[derive(Clone)]
pub(crate) struct RemoteDocument {
    pub id: String,
    pub unique_id: String,
    pub size: Option<u64>,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
    /// An owner's upload the transport keeps as a file (`kept_file`), never
    /// downloaded whole.
    pub kept: bool,
    /// That upload is a checked video.
    pub video: bool,
}

#[derive(Clone)]
pub(crate) struct ReplyDocument {
    pub document: RemoteDocument,
    pub caption: Option<String>,
}

/// Quoted prompt context only, held in memory: never persisted or a command.
#[derive(Clone)]
pub(crate) struct ReplyText {
    pub text: String,
    /// The owner wrote it; otherwise this bot did, for the agent.
    pub owner: bool,
}

#[derive(Clone)]
pub(crate) struct RemoteVoice {
    pub id: String,
    pub unique_id: String,
    pub size: Option<u64>,
    pub duration: u32,
}

#[derive(Clone)]
pub(crate) struct Callback {
    pub id: String,
    pub data: String,
    /// Exact bot-authored message clicked, verified by the adapter.
    pub message_id: String,
}

#[derive(Clone, Copy)]
pub(crate) enum Format {
    Plain,
    Markdown,
    Question,
}

/// A final reply's video or audio file as kept: its blob, its link's text
/// when that says more than the file's name, and whether it sounds.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Attached {
    pub blob: app_wire::BlobRef,
    pub label: String,
    pub notify: bool,
}

pub(crate) struct Rendered {
    /// Adapter-owned payload; routing does not interpret platform formatting fields.
    pub payload: Value,
}

/// Confirmed input disposition; uncertain outcomes must remain unmarked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputOutcome {
    Accepted,
    Rejected,
}

/// A metadata rename never shares the agent-input uncertainty checkpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RenameOutcome {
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
pub(crate) struct HistoryDeferred;

impl std::fmt::Display for HistoryDeferred {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("history backfill deferred to a later tick")
    }
}

impl std::error::Error for HistoryDeferred {}

#[derive(Debug)]
pub(crate) struct Refused {
    pub(crate) retry_after: Option<Duration>,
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
pub(crate) struct MessageGone;

impl std::fmt::Display for MessageGone {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the message to edit is gone or cannot be edited")
    }
}

impl std::error::Error for MessageGone {}

/// A bounded single-line journal form of an internal error chain.
pub(crate) fn diagnostic(error: &anyhow::Error) -> String {
    format!("{error:#}")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StatusCreateOutcome {
    Created(String),
    Deferred(Duration),
    Uncertain,
}

/// A prompt or final reply read back from an agent's transcript.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(crate) struct HistoryEntry {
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
    /// Who sent a prompt the owner did not: as its text names it in the
    /// worker's history, else as the worker's prompts list it.
    #[serde(default, deserialize_with = "crate::router::receipts::history_origin")]
    pub origin: Option<PromptOrigin>,
    /// A final reply's linked local images and videos, resolved against the
    /// agent's working directory, in order.
    #[serde(skip)]
    pub files: Vec<std::path::PathBuf>,
}

/// Who sent a prompt in the owner's place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PromptOrigin {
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
pub(crate) fn shared_project(person: &str, project: &str) -> String {
    format!("{project}{SHARED_PROJECT}{person}")
}

/// The sharer's project and person, for a [`shared_project`].
pub(crate) fn split_shared_project(project: &str) -> Option<(&str, &str)> {
    let (name, person) = project.rsplit_once(SHARED_PROJECT)?;
    muxscope_protocol::valid_person_name(person).then_some((name, person))
}

/// A project's name as people see it: a shared one with its sharer.
pub(crate) fn project_label(project: &str) -> std::borrow::Cow<'_, str> {
    match split_shared_project(project) {
        Some((name, person)) => format!("{name} · {person}").into(),
        None => project.into(),
    }
}

/// One bound agent chat, as the router last read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chat {
    pub destination: Destination,
    pub conversation_key: String,
    /// The worker's muted flag for its agent: messages into the chat notify
    /// no one, but for the agent's alerts.
    pub muted: bool,
    /// The owner keeps the conversation: auto-delete never removes it.
    pub kept: bool,
    /// It goes once idle, stopped first while live.
    pub ephemeral: bool,
    /// When auto-delete will remove the conversation.
    pub deletes_ms: Option<i64>,
    /// The project machine its agent runs in.
    pub machine: Option<crate::app_wire::AgentMachine>,
    /// The project file that declares its agent.
    pub declared: Option<crate::app_wire::Declared>,
    /// Another person shares it with this one.
    pub shared: Option<crate::app_wire::SharedFrom>,
    /// The sharer's own conversation key, which their reference links hash.
    pub shared_key: Option<String>,
    /// Who this person shares it with.
    pub shares: Vec<crate::app_wire::ShareTo>,
    /// Its session reloads for the admin's new tools once idle.
    pub reload_pending: bool,
}

/// A note between the people of a shared chat, as the sharer's worker lists it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub(crate) struct PersonNote {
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
            muxscope_protocol::valid_person_name(&person.name)
                && muxscope_protocol::sharing::valid_display_name(&person.display_name)
        };
        !self.text.trim().is_empty()
            && self.text.chars().count() <= 4_000
            && person(&self.from)
            && !self.mentions.is_empty()
            && self.mentions.len() <= 16
            && self.mentions.iter().all(person)
    }

    /// Whether it mentions `me`, written by someone else.
    pub(crate) fn for_me(&self, me: &str) -> bool {
        self.from.name != me && self.mentions.iter().any(|person| person.name == me)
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

pub(crate) trait Transport: Send {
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
    /// Whether a refused owner message carries why on itself
    /// (`explain_rejection`), rather than in a notice beside it.
    fn explains_rejections(&self) -> bool {
        false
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
    /// Whether the chat shows notices that only report an agent's state
    /// (resumed, unknown, a question only its terminal can answer), which a
    /// client showing that state elsewhere leaves out.
    fn shows_status_notices(&self) -> bool {
        true
    }
    /// Shows an accepted prompt's delivery on the owner's message, or clears
    /// it with `None`; false when the transport shows none. Best effort, never replayed.
    fn input_delivery(
        &mut self,
        _destination: &Destination,
        _message_id: &str,
        _delivery: Option<app_wire::Receipt>,
    ) -> Result<bool> {
        Ok(false)
    }
    /// Initial history boundary for a newly created topic, saved with its binding.
    fn created_cursor(&self, destination: &Destination) -> Option<HistoryCursor>;
    fn groups_projects(&self) -> bool;
    fn create_group(&mut self, project: &str) -> Result<String>;
    fn create(&mut self, name: &str, group: Option<&str>) -> Result<Destination>;
    /// Errors guarantee that no rename mutation was attempted.
    fn rename(&mut self, destination: &Destination, name: &str) -> Result<RenameOutcome>;
    /// Read-only confirmation; unsupported platforms return false.
    fn confirm_rename(&mut self, destination: &Destination, name: &str) -> Result<bool>;
    /// Whether renaming a topic leaves its place in the owner's list alone.
    /// Where a rename bumps the topic, an exited agent keeps a stale idle title.
    fn silent_renames(&self) -> bool {
        false
    }
    /// Whether question menus also carry a structured card for native display.
    fn question_cards(&self) -> bool {
        false
    }
    /// Whether the worker holds agents' alerts until this transport shows
    /// what they announce, as the app does, whose pushes open its chats.
    fn holds_alerts(&self) -> bool {
        false
    }
    /// Whether the owner may answer a provider's permission dialog here, with
    /// buttons bound to it: the app's devices, never a chat service.
    fn approval_buttons(&self) -> bool {
        false
    }
    /// Whether a message this transport sent still shows, where it can tell:
    /// `Some(false)` for one it no longer holds, as the app's chats after a
    /// restart; `None` when it cannot know, as a chat service's.
    fn shows_message(&self, _destination: &Destination, _id: &str) -> Option<bool> {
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
    /// Whether this transport's clients open `muxscope://` references
    /// themselves; for any other the router rewrites them first.
    fn native_references(&self) -> bool {
        false
    }
    fn render(&self, text: &str, format: Format) -> Result<Vec<Rendered>>;
    /// An agent's final reply, with the anchor its references name it by.
    fn render_final(&self, text: &str, _anchor: &str) -> Result<Vec<Rendered>> {
        self.render(text, Format::Markdown)
    }
    fn render_progress(&self, text: &str) -> Result<Rendered>;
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
    /// Takes a permission dialog's buttons away and shows how it ended where
    /// they were.
    fn settle_approval(
        &mut self,
        destination: &Destination,
        message_id: &str,
        _decision: app_wire::ApprovalDecision,
    ) -> Result<()> {
        self.clear_keyboard(destination, message_id)
    }
    fn download(&mut self, photo: &RemotePhoto) -> Result<muxscope_media::Image>;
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
    fn download_voice(&mut self, voice: &RemoteVoice) -> Result<muxscope_transcription::Audio>;
    fn send_image(
        &mut self,
        destination: &Destination,
        image: &muxscope_media::Image,
        caption: Option<&str>,
    ) -> Result<()>;
    /// A router tick begins: budgets that bound one tick's work start over.
    fn new_tick(&mut self) {}
    /// Whether a final reply's local videos and audio files attach here;
    /// elsewhere they stay links.
    fn takes_media(&self) -> bool {
        false
    }
    /// Keeps a final reply's linked video or audio file (`kind` by its link),
    /// the same copy each time for that reply (`anchor`) and file; a refusal
    /// is told beside the reply.
    fn pin_media(
        &mut self,
        _destination: &Destination,
        _anchor: &str,
        _kind: muxscope_media::video::Linked,
        _path: &std::path::Path,
    ) -> std::result::Result<app_wire::BlobRef, muxscope_media::video::Refusal> {
        Err(muxscope_media::video::Refusal::Unsupported)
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
    /// Shows a video or audio file `pin_media` kept, after its reply's text,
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
    /// Whether progress after an owner prompt starts a new message below it,
    /// rather than editing the one above.
    fn progress_follows_input(&self) -> bool {
        false
    }
    /// The most of a running turn one progress message shows, in UTF-16 units.
    /// `Some` continues a turn that outgrows it in a new message below, leaving
    /// the full one as it was; `None` shows the newest text in one message.
    fn progress_pages(&self) -> Option<usize> {
        None
    }
    /// Whether the transport shows earlier conversation from transcripts, because it keeps none.
    fn wants_history(&self) -> bool {
        false
    }
    /// A note between the people of a shared chat (`live` when written since
    /// this plugin started, else read back). `me` is this person's name. Chat
    /// platforms post a live one as plain text; nothing reaches the agent.
    fn show_person_note(
        &mut self,
        destination: &Destination,
        note: &PersonNote,
        live: bool,
        _me: &str,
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
    /// Live display of a running agent's tool calls in flight, oldest first.
    fn show_tools(&mut self, _destination: &Destination, _tools: &[app_wire::ToolCall]) {}
    /// An agent's timer started: a countdown to alert `id`, in `destination`
    /// or, without one, the root chat. Best effort and never retried, as are
    /// `alert` and `timer_cancelled`; only the app shows them.
    fn timer_started(
        &mut self,
        _destination: Option<&Destination>,
        _id: u64,
        _text: &str,
        _ends_ms: i64,
        _sound: app_wire::AlertSound,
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

use backend::Backend;
use muxscope_protocol::Topic;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub struct Runtime {
    stop: Arc<AtomicBool>,
    workers: Vec<Worker>,
}

struct Worker {
    health: Arc<AtomicU8>,
    thread: JoinHandle<()>,
}

enum Platform {
    Telegram(TelegramSettings),
    Discord(DiscordSettings),
    App(AppSettings, Arc<app_server::Options>),
}

impl Platform {
    fn name(&self) -> &'static str {
        match self {
            Self::Telegram(_) => "telegram",
            Self::Discord(_) => "discord",
            Self::App(..) => "app",
        }
    }

    /// What this platform's running-turn progress shows. The app shows each
    /// response as its own message and always gets readable thinking and tool
    /// calls, for each device to show or hide; the others follow the settings.
    fn progress(
        &self,
        mut progress: muxscope_protocol::ProgressContent,
    ) -> muxscope_protocol::ProgressContent {
        if let Self::App(..) = self {
            progress.tool_calls = true;
            progress.separate_responses = true;
            progress.reasoning = true;
        }
        progress
    }

    fn connect(&self, stop: Arc<AtomicBool>) -> Result<Box<dyn Transport>> {
        match self {
            Self::Telegram(config) => Ok(Box::new(telegram::Telegram::connect(config, stop)?)),
            Self::Discord(config) => Ok(Box::new(discord::Discord::connect(config, stop)?)),
            Self::App(config, options) => Ok(Box::new(app::App::connect(config, options, stop)?)),
        }
    }
}

/// Everything one running plugin needs besides its own settings table.
pub struct Options {
    pub settings: Settings,
    pub master: muxscope_protocol::Master,
    /// The notification state directory holding router checkpoints.
    pub directory: PathBuf,
    /// The core's control socket.
    pub control: PathBuf,
}

impl Runtime {
    pub fn start(options: Options) -> Result<Option<Self>> {
        let Options {
            settings,
            master,
            directory,
            control,
        } = options;
        validate(&settings, &master)?;
        if !settings.enabled() {
            return Ok(None);
        }
        let mut runtime = Self {
            stop: Arc::new(AtomicBool::new(false)),
            workers: Vec::new(),
        };
        // References that open nowhere else link to the web client there.
        let public_url = settings.app.as_ref().map(|app| app.public_url.clone());
        let platforms = settings
            .telegram
            .map(Platform::Telegram)
            .into_iter()
            .chain(settings.discord.map(Platform::Discord))
            .chain(settings.app.map(|config| {
                Platform::App(
                    config,
                    Arc::new(app_server::Options {
                        directory: directory.clone(),
                        control: control.clone(),
                        teams: true,
                        voice_max_seconds: settings.voice.max_seconds,
                        rewrite: settings.narration.rewrite.clone(),
                        master_project: master.project.clone(),
                        kept_project: master.kept.clone(),
                        idle: app_server::IDLE,
                    }),
                )
            }));
        for platform in platforms {
            let health = Arc::new(AtomicU8::new(0));
            let shutdown = runtime.stop.clone();
            let status = health.clone();
            let directory = directory.clone();
            let control = control.clone();
            let progress = platform.progress(settings.progress);
            let master = master.clone();
            let idle_timeout = settings.idle_timeout;
            let voice = settings.voice;
            let public_url = public_url.clone();
            let name = platform.name();
            let thread = thread::Builder::new()
                .name(format!("messaging-{name}"))
                .spawn(move || {
                    // Voice and speech run on their own threads. The router beats
                    // before each bounded operation, the longest a 60 s download.
                    let heartbeat = Arc::new(muxscope_protocol::Heartbeat::new(
                        format!("{name} messaging"),
                        ROUTER_WATCH,
                    ));
                    while !shutdown.load(Ordering::Acquire) {
                        heartbeat.beat();
                        let connected = (|| -> Result<(router::Router, Backend, Arc<muxscope_protocol::Client>)> {
                            let transport = platform.connect(shutdown.clone())?;
                            let holds_alerts = transport.holds_alerts();
                            let path = directory.join(format!(
                                "messaging-{}-{}-{}.json",
                                transport.platform(), transport.account(), transport.owner()
                            ));
                            let client = Arc::new(
                                muxscope_protocol::Client::connect(&control, "messaging")?
                            );
                            // Subscribe before the first full read so no change is missed.
                            client.subscribe(&[Topic::Agents, Topic::Transcripts,
                                Topic::History, Topic::Deletions, Topic::Alerts, Topic::Live, Topic::Prompts,
                                Topic::Shares, Topic::Notes, Topic::People])?;
                            let backend = Backend::Client(client.clone());
                            let transcriber = muxscope_transcription::Worker::offered(&client, control.clone(), "messaging")?
                                .map(|worker| Box::new(worker) as Box<dyn muxscope_transcription::Transcriber>);
                            let mut router = router::Router::open(path, backend.clone(), transport,
                                master.project.clone(), shutdown.clone(), transcriber)?;
                            let options = client.call("launch_options", serde_json::json!({}))?;
                            router.configure_default_provider(default_provider(&options));
                            router.configure_heartbeat(heartbeat.clone());
                            router.configure_master_start(options["master_start"] == true);
                            router.configure_launch_providers(launch_providers(&options));
                            router.configure_progress(progress);
                            router.configure_sessions(master.sessions.clone());
                            router.configure_idle_timeout(idle_timeout);
                            router.configure_voice(voice);
                            router.configure_web_links(public_url.clone());
                            // Without the hold, alerts go out on their own time.
                            router.configure_alert_hold(holds_alerts
                                && client.call("hold_alerts", serde_json::json!({})).is_ok());
                            Ok((router, backend, client))
                        })();
                        match connected {
                            Ok((mut router, backend, client)) => {
                                let inbox = Arc::new(Inbox::default());
                                // Without its pump the router would never see a change.
                                let Ok(pump) = spawn_pump(client, inbox.clone(), shutdown.clone()) else {
                                    status.store(2, Ordering::Release);
                                    thread::park_timeout(Duration::from_secs(5));
                                    continue;
                                };
                                router.set_inbox(inbox.clone());
                                // When ticks began failing, to say how long once they pass.
                                let mut blocked: Option<Instant> = None;
                                // The worker's transcription is asked again now and then: a
                                // person's comes with their link to the admin, and goes.
                                let mut voice_checked = Instant::now();
                                // A lost control connection cannot recover: reconnect with
                                // a fresh router, which reloads its durable checkpoint.
                                while !shutdown.load(Ordering::Acquire) && !backend.closed() {
                                    heartbeat.beat();
                                    // Read before the tick: a change that arrives during it
                                    // may be taken after the step that acts on it, and must
                                    // still start the next tick at once.
                                    let seen = inbox.generation();
                                    if voice_checked.elapsed() >= VOICE_RECHECK {
                                        voice_checked = Instant::now();
                                        if let Ok(client) = muxscope_protocol::Client::connect(&control, "messaging") {
                                            if let Ok(offered) = muxscope_transcription::Worker::offered(&client, control.clone(), "messaging") {
                                                router.offer_worker_transcription(offered.map(|worker| {
                                                    Box::new(worker) as Box<dyn muxscope_transcription::Transcriber>
                                                }));
                                            }
                                            client.close();
                                        }
                                    }
                                    let ticked = router.tick();
                                    let next = if ticked.is_ok() { 1 } else { 2 };
                                    let previous = status.swap(next, Ordering::Release);
                                    if previous != next
                                        && let Err(error) = &ticked
                                    {
                                        blocked = Some(Instant::now());
                                        eprintln!("{name} messaging unavailable or blocked ({}); preserving delivery checkpoints", diagnostic(error));
                                    } else if previous == 2
                                        && next == 1
                                        && let Some(since) = blocked.take()
                                    {
                                        eprintln!("{name} messaging available again after {}s", since.elapsed().as_secs());
                                    }
                                    // Core changes wake at once; local deadlines use the bound.
                                    if !inbox.has_events() {
                                        inbox.wait(seen, TICK);
                                    }
                                }
                                drop(router);
                                let _ = pump.join();
                                if status.swap(2, Ordering::Release) != 2 {
                                    eprintln!("{name} messaging lost its control connection; preserving delivery checkpoints");
                                }
                                thread::park_timeout(Duration::from_secs(5));
                            }
                            Err(_) => {
                                if status.swap(2, Ordering::Release) != 2 {
                                    eprintln!("{name} messaging connection or state unavailable; check credentials and private messaging state");
                                }
                                thread::park_timeout(Duration::from_secs(5));
                            }
                        }
                    }
                })?;
            runtime.workers.push(Worker { health, thread });
        }
        Ok(Some(runtime))
    }

    pub fn status(&self) -> &'static str {
        if self
            .workers
            .iter()
            .any(|worker| worker.health.load(Ordering::Acquire) == 2)
        {
            "unavailable"
        } else if self
            .workers
            .iter()
            .any(|worker| worker.health.load(Ordering::Acquire) == 0)
        {
            "starting"
        } else {
            "running"
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for worker in &self.workers {
            worker.thread.thread().unpark();
        }
        for worker in self.workers.drain(..) {
            let _ = worker.thread.join();
        }
    }
}

/// The longest a router waits for core events before handling local deadlines.
/// How long the router thread may go without a beat: past its longest
/// bounded operation, a Telegram download (60 s).
const ROUTER_WATCH: Duration = Duration::from_secs(90);
const TICK: Duration = Duration::from_millis(500);

/// Move core events into the router's inbox until the connection or the
/// runtime ends. A closed connection still wakes the router to notice it.
/// The provider new sessions start with, as the worker's `launch_options`
/// says; Claude when it cannot say.
fn default_provider(options: &serde_json::Value) -> muxscope_protocol::Provider {
    options["default_provider"]
        .as_str()
        .and_then(muxscope_protocol::Provider::parse)
        .unwrap_or(muxscope_protocol::Provider::Claude)
}

/// The providers the worker launches, as its `launch_options` lists them.
fn launch_providers(options: &serde_json::Value) -> Vec<muxscope_protocol::Provider> {
    options["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["provider"].as_str())
        .filter_map(muxscope_protocol::Provider::parse)
        .collect()
}

fn spawn_pump(
    client: Arc<muxscope_protocol::Client>,
    inbox: Arc<Inbox>,
    shutdown: Arc<AtomicBool>,
) -> std::io::Result<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("messaging-events".into())
        .spawn(move || {
            while !shutdown.load(Ordering::Acquire) {
                match client.next_event(Duration::from_millis(250)) {
                    Ok(Some(event)) => inbox.push(event),
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
            inbox.notify();
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_tails_start_at_boundaries_behind_a_marker_and_keep_quotes() {
        assert_eq!(utf16_tail("short text", 4000), "short text");
        let words = "alpha beta gamma delta epsilon";
        let tail = utf16_tail(words, 20);
        assert!(tail.starts_with("…\n"), "{tail}");
        assert!(tail.encode_utf16().count() <= 20);
        let body = tail.trim_start_matches("…\n");
        assert!(
            words.ends_with(body) && words.contains(&format!(" {body}")),
            "{tail}"
        );

        let lines = format!("{}\nsecond line\nthird line", "x".repeat(50));
        let tail = utf16_tail(&lines, 30);
        assert_eq!(tail, "…\nsecond line\nthird line");

        let quoted = format!("{}\n> reasoning words that keep going on", "x".repeat(50));
        let tail = utf16_tail(&quoted, 30);
        assert!(tail.starts_with("…\n> "), "{tail}");
        assert!(tail.encode_utf16().count() <= 30);

        let emoji = "😀".repeat(3000);
        let tail = utf16_tail(&emoji, 4000);
        assert!(tail.encode_utf16().count() <= 4000);
        assert!(tail.trim_start_matches("…\n").chars().all(|ch| ch == '😀'));

        // Multi-byte text across the line and word search windows.
        let dashes = "—".repeat(3000);
        let tail = utf16_tail(&dashes, 2000);
        assert!(tail.encode_utf16().count() <= 2000);
        assert!(tail.trim_start_matches("…\n").chars().all(|ch| ch == '—'));
    }

    #[test]
    fn the_app_always_gets_marked_thinking_and_tool_calls_and_the_others_follow_the_settings() {
        let hidden = muxscope_protocol::ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        };
        let app = || {
            Platform::App(
                AppSettings {
                    listen: app_listen(),
                    public_url: "wss://example.invalid/app".into(),
                    apns: None,
                    web_push: Default::default(),
                    web: None,
                },
                Arc::new(app_server::Options {
                    directory: PathBuf::new(),
                    control: PathBuf::new(),
                    teams: false,
                    voice_max_seconds: VoiceSettings::default().max_seconds,
                    rewrite: None,
                    master_project: String::new(),
                    kept_project: String::new(),
                    idle: app_server::IDLE,
                }),
            )
        };
        let progress = app().progress(hidden);
        assert!(progress.reasoning && progress.separate_responses && progress.commentary);
        assert!(progress.tool_calls);
        let (discord, _) = discord_settings();
        for platform in [
            Platform::Discord(discord.discord.unwrap()),
            Platform::Telegram(TelegramSettings {
                owner_id: 1,
                token: TokenSource::Env {
                    env: "MUXSCOPE_TELEGRAM_TEST_TOKEN".into(),
                },
            }),
        ] {
            for reasoning in [false, true] {
                let progress = platform.progress(muxscope_protocol::ProgressContent {
                    reasoning,
                    ..hidden
                });
                assert_eq!(progress.reasoning, reasoning);
                assert!(!progress.separate_responses && !progress.tool_calls);
            }
        }
    }

    #[test]
    fn progress_tails_keep_a_cut_thinking_response_marked() {
        let text = format!(
            "\u{2029}Before\n\n\u{2029}\u{FDD0}{}\u{2029}\n\n\u{2029}After",
            "think ".repeat(1000)
        );
        let tail = utf16_tail(&text, 2000);
        assert!(tail.encode_utf16().count() <= 2000, "{tail}");
        assert!(tail.starts_with("\u{2029}\u{FDD0}…\nthink"), "{tail:?}");
        let split = app_wire::responses(&tail);
        assert_eq!(split.thinking, [0]);
        assert_eq!(split.responses[1], "After");
        // Cut right at the marker.
        let text = format!("{}\n\u{FDD0}Thinking\u{2029}", "x".repeat(50));
        let tail = utf16_tail(&text, 20);
        assert_eq!(tail, "\u{2029}\u{FDD0}…\nThinking\u{2029}");
        // Past the thinking response, the cut is ordinary.
        let text = format!(
            "\u{2029}\u{FDD0}Old\u{2029}\n\n\u{2029}{}",
            "word ".repeat(100)
        );
        assert!(utf16_tail(&text, 50).starts_with("…\nword"));
    }

    fn discord_settings() -> (Settings, muxscope_protocol::Master) {
        (
            Settings {
                discord: Some(DiscordSettings {
                    owner_id: "123456789012345678".into(),
                    guild_id: "234567890123456789".into(),
                    category_id: "456789012345678901".into(),
                    channel_id: "345678901234567890".into(),
                    token: TokenSource::Env {
                        env: "MUXSCOPE_DISCORD_TEST_TOKEN".into(),
                    },
                }),
                ..Settings::default()
            },
            muxscope_protocol::Master::default(),
        )
    }

    #[test]
    fn the_listening_rewrite_is_messagings_own_and_checked() {
        let master = muxscope_protocol::Master::default();
        let parse = |text: &str| -> Result<Settings> {
            let settings: Settings = toml::from_str(text)?;
            validate(&settings, &master)?;
            Ok(settings)
        };
        let settings =
            parse("[narration.rewrite]\nprovider = 'claude'\nmodel = 'haiku'\neffort = 'low'\n")
                .unwrap();
        assert!(settings.narration.rewrite.is_some());
        assert!(parse("[narration.rewrite]\ncommand = ['/bin/rewrite']\n").is_ok());
        for bad in [
            "[narration.rewrite]\nprovider = 'gemini'\n",
            "[narration.rewrite]\nprovider = 'claude'\ncommand = ['x']\n",
            "[narration.rewrite]\nprovider = 'claude'\neffort = 'max'\n",
            "[narration.rewrite]\nprovider = 'claude'\ntimeout_seconds = 1\n",
            "[narration]\nvoice = 'abc'\n",
            "[speech]\nvoice = 'cove'\n",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn discord_configuration_requires_exact_scope_and_valid_token_source() {
        let (mut settings, mut master) = discord_settings();
        validate(&settings, &master).unwrap();
        for id in ["0", "-1", "01", "../123", "18446744073709551616"] {
            settings.discord.as_mut().unwrap().channel_id = id.into();
            assert!(validate(&settings, &master).is_err(), "{id}");
        }
        (settings, master) = discord_settings();
        settings.discord.as_mut().unwrap().category_id = "0".into();
        assert!(validate(&settings, &master).is_err());
        (settings, master) = discord_settings();
        settings.discord.as_mut().unwrap().category_id =
            settings.discord.as_ref().unwrap().channel_id.clone();
        assert!(validate(&settings, &master).is_err());
        (settings, master) = discord_settings();
        settings.discord.as_mut().unwrap().token = TokenSource::Env {
            env: "INVALID-NAME".into(),
        };
        assert!(validate(&settings, &master).is_err());
        settings.discord.as_mut().unwrap().token = TokenSource::Command {
            command: vec![
                "pass-cli".into(),
                "item".into(),
                "view".into(),
                "pass://share/item/password".into(),
            ],
        };
        validate(&settings, &master).unwrap();
        settings.discord.as_mut().unwrap().token = TokenSource::Command {
            command: Vec::new(),
        };
        assert!(validate(&settings, &master).is_err());
    }
}
