mod discord;
mod discord_components;
mod photo_cache;
mod presentation;
mod questions;
mod replies;
pub(crate) mod router;
pub(crate) mod telegram;

use crate::credentials::TokenSource;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

const QUESTION_REPLY_PREFIX: &str = "Muxscope question reply:\n";
const QUESTION_PREFIX: &str = "Muxscope question:\n";

/// Literal text with explicit UTF-16 bold ranges, never parsed as user Markdown.
#[derive(Default)]
pub(crate) struct StyledText {
    text: String,
    bold: Vec<(usize, usize)>,
    units: usize,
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

fn utf16_tail(text: &str, limit: usize) -> &str {
    let mut units = 0;
    let mut start = text.len();
    for (offset, ch) in text.char_indices().rev() {
        if units + ch.len_utf16() > limit {
            break;
        }
        units += ch.len_utf16();
        start = offset;
    }
    &text[start..]
}

pub(crate) const MAX_DOCUMENT_BYTES: usize = 20 * 1024 * 1024;

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub socket: Option<PathBuf>,
    pub master_project: String,
    pub(crate) master_start: Option<crate::master_start::Settings>,
    pub sessions: crate::session_profiles::Settings,
    pub telegram: Option<TelegramSettings>,
    pub discord: Option<DiscordSettings>,
    pub(crate) transcription: Option<crate::transcription::Settings>,
    pub(crate) speech: Option<crate::speech::Settings>,
    pub(crate) progress: crate::mcp_messages::ProgressContent,
    pub idle_timeout: IdleTimeoutSettings,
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
            "messaging.idle_timeout.timeout_secs must be positive and fit a millisecond timestamp"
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

impl Settings {
    pub(crate) fn enabled(&self) -> bool {
        self.telegram.is_some() || self.discord.is_some()
    }
}

pub fn validate(settings: &Settings) -> Result<()> {
    settings.sessions.validate()?;
    settings.idle_timeout.validate()?;
    if let Some(start) = &settings.master_start {
        start.validate()?;
        ensure!(
            !settings.master_project.trim().is_empty(),
            "messaging.master_start requires messaging.master_project"
        );
    }
    if let Some(transcription) = &settings.transcription {
        crate::transcription::validate(transcription)?;
    }
    if let Some(speech) = &settings.speech {
        crate::speech::validate(speech)?;
    }
    if settings.enabled() {
        ensure!(
            settings
                .socket
                .as_ref()
                .is_some_and(|path| path.is_absolute()),
            "messaging.socket must be an absolute tmux socket path"
        );
    }
    if let Some(telegram) = &settings.telegram {
        ensure!(
            telegram.owner_id > 0,
            "messaging.telegram.owner_id must be positive"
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
                "messaging.discord.{field} must be a canonical positive Discord ID string"
            );
        }
        ensure!(
            discord.category_id != discord.channel_id,
            "messaging.discord.category_id and channel_id must be distinct"
        );
        discord.token.validate()?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Destination {
    pub channel: String,
    /// Bound conversation destination: Telegram topic or Discord text channel.
    pub thread: Option<String>,
    /// Exact owning project category for a grouped conversation destination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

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
    pub callback: Option<Callback>,
    /// Authorized Telegram album identity, retained even when its media is malformed.
    pub media_group_id: Option<String>,
    pub album_invalid: bool,
    /// Additional members in message order; only populated after quiet collection.
    pub album: Vec<Incoming>,
    pub album_target: Option<(String, String)>,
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
}

#[derive(Clone)]
pub(crate) struct ReplyDocument {
    pub document: RemoteDocument,
    pub caption: Option<String>,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StatusCreateOutcome {
    Created(String),
    Deferred(Duration),
    Uncertain,
}

/// Independent, bounded media delivery; never owns router checkpoints.
pub(crate) trait AudioSender: Send {
    fn send(&mut self, destination: &Destination, audio: &crate::speech::Audio) -> Result<()>;
}

pub(crate) trait Transport: Send {
    fn platform(&self) -> &str;
    fn account(&self) -> &str;
    fn owner(&self) -> &str;
    fn bot_username(&self) -> Option<&str> {
        None
    }
    fn audio_sender(&self) -> Result<Box<dyn AudioSender>> {
        anyhow::bail!("Speech delivery is not supported by this transport")
    }
    fn poll(
        &mut self,
        offset: Option<i64>,
        destinations: &[Destination],
        history: &[HistoryCursor],
    ) -> Result<Vec<Incoming>>;
    /// Optional best-effort outcome display; callers must not replay on failure.
    fn acknowledge_input(
        &mut self,
        _destination: &Destination,
        _message_id: &str,
        _outcome: InputOutcome,
    ) -> Result<()> {
        anyhow::bail!("Input acknowledgement is not supported by this transport")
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
    fn render(&self, text: &str, format: Format) -> Result<Vec<Rendered>>;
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
    fn download(&mut self, photo: &RemotePhoto) -> Result<crate::media::Image>;
    /// Return original bytes only; metadata is untrusted and errors must be sanitized.
    fn download_document(&mut self, _document: &RemoteDocument) -> Result<Vec<u8>> {
        anyhow::bail!("Document downloads are not supported by this transport")
    }
    /// Errors are displayed to the owner: return sanitized diagnostics only,
    /// never credential URLs, file identifiers, response bodies, or audio content.
    fn download_voice(&mut self, voice: &RemoteVoice) -> Result<crate::transcription::Audio>;
    fn send_image(
        &mut self,
        destination: &Destination,
        image: &crate::media::Image,
        caption: Option<&str>,
    ) -> Result<()>;
    fn answer_callback(&mut self, id: &str, text: &str) -> Result<()>;
    /// Read-only native dashboard drill-downs; never authorize agent mutations.
    fn is_private_view(&self, _callback_id: &str) -> bool {
        false
    }
    fn answer_view(&mut self, _id: &str, _message: &Rendered) -> Result<()> {
        anyhow::bail!("Private dashboard views are not supported by this transport")
    }
    fn request_reply(&mut self, destination: &Destination, text: &str) -> Result<String>;
}

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub(crate) struct Runtime {
    stop: Arc<AtomicBool>,
    workers: Vec<Worker>,
}

struct Worker {
    health: Arc<AtomicU8>,
    thread: JoinHandle<()>,
}

enum Backend {
    Telegram(TelegramSettings),
    Discord(DiscordSettings),
}

impl Backend {
    fn name(&self) -> &'static str {
        match self {
            Self::Telegram(_) => "telegram",
            Self::Discord(_) => "discord",
        }
    }

    fn connect(&self, stop: Arc<AtomicBool>) -> Result<Box<dyn Transport>> {
        match self {
            Self::Telegram(config) => Ok(Box::new(telegram::Telegram::connect(config, stop)?)),
            Self::Discord(config) => Ok(Box::new(discord::Discord::connect(config, stop)?)),
        }
    }
}

impl Runtime {
    pub(crate) fn start(settings: Settings, directory: PathBuf) -> Result<Option<Self>> {
        validate(&settings)?;
        if !settings.enabled() {
            return Ok(None);
        }
        let socket = settings.socket.expect("validated messaging socket");
        let mut runtime = Self {
            stop: Arc::new(AtomicBool::new(false)),
            workers: Vec::new(),
        };
        let backends = settings
            .telegram
            .map(Backend::Telegram)
            .into_iter()
            .chain(settings.discord.map(Backend::Discord));
        for backend in backends {
            let health = Arc::new(AtomicU8::new(0));
            let shutdown = runtime.stop.clone();
            let status = health.clone();
            let directory = directory.clone();
            let socket = socket.clone();
            let transcription = settings.transcription.clone();
            let speech = settings.speech.clone();
            let progress = settings.progress;
            let master_project = settings.master_project.clone();
            let master_start = settings.master_start.clone();
            let sessions = settings.sessions.clone();
            let idle_timeout = settings.idle_timeout;
            let name = backend.name();
            let thread = thread::Builder::new()
                .name(format!("messaging-{name}"))
                .spawn(move || {
                    while !shutdown.load(Ordering::Acquire) {
                        let connected = (|| -> Result<router::Router> {
                            let transport = backend.connect(shutdown.clone())?;
                            let path = directory.join(format!(
                                "messaging-{}-{}-{}.json",
                                transport.platform(), transport.account(), transport.owner()
                            ));
                            let control = crate::mcp_control::Control::new(
                                crate::tmux::Tmux::new(Some(socket.clone()))?
                            );
                            let transcriber = transcription.as_ref()
                                .map(crate::transcription::create).transpose()?;
                            let mut router = router::Router::new(path, control, transport,
                                master_project.clone(), shutdown.clone(), transcriber)?;
                            router.configure_personal_hub(crate::personal_hub::load_config()?, socket.clone());
                            router.configure_speech(speech.as_ref()
                                .map(crate::speech::create).transpose()?);
                            router.configure_progress(progress);
                            router.configure_master_start(master_start.clone());
                            router.configure_sessions(sessions.clone());
                            router.configure_idle_timeout(idle_timeout);
                            Ok(router)
                        })();
                        match connected {
                            Ok(mut router) => {
                                while !shutdown.load(Ordering::Acquire) {
                                    let next = if router.tick().is_ok() { 1 } else { 2 };
                                    if status.swap(next, Ordering::Release) != next && next == 2 {
                                        eprintln!("{name} messaging unavailable or blocked; preserving delivery checkpoints");
                                    }
                                    thread::park_timeout(Duration::from_millis(500));
                                }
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

    pub(crate) fn status(&self) -> &str {
        if self
            .workers
            .iter()
            .any(|worker| worker.health.load(Ordering::Acquire) == 2)
        {
            "unavailable or blocked"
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

#[cfg(test)]
mod tests {
    use super::*;

    fn discord_settings() -> Settings {
        Settings {
            socket: Some("/tmp/muxscope-discord-test.sock".into()),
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
        }
    }

    #[test]
    fn discord_configuration_requires_exact_scope_and_valid_token_source() {
        let mut settings = discord_settings();
        validate(&settings).unwrap();
        settings.socket = None;
        assert!(validate(&settings).is_err());
        settings.socket = Some("relative.sock".into());
        assert!(validate(&settings).is_err());
        settings = discord_settings();
        for id in ["0", "-1", "01", "../123", "18446744073709551616"] {
            settings.discord.as_mut().unwrap().channel_id = id.into();
            assert!(validate(&settings).is_err(), "{id}");
        }
        settings = discord_settings();
        settings.discord.as_mut().unwrap().category_id = "0".into();
        assert!(validate(&settings).is_err());
        settings = discord_settings();
        settings.discord.as_mut().unwrap().category_id =
            settings.discord.as_ref().unwrap().channel_id.clone();
        assert!(validate(&settings).is_err());
        settings = discord_settings();
        settings.discord.as_mut().unwrap().token = TokenSource::Env {
            env: "INVALID-NAME".into(),
        };
        assert!(validate(&settings).is_err());
        settings.discord.as_mut().unwrap().token = TokenSource::Command {
            command: vec![
                "pass-cli".into(),
                "item".into(),
                "view".into(),
                "pass://share/item/password".into(),
            ],
        };
        validate(&settings).unwrap();
        settings.discord.as_mut().unwrap().token = TokenSource::Command {
            command: Vec::new(),
        };
        assert!(validate(&settings).is_err());
    }
    #[test]
    fn master_start_is_opt_in_and_requires_explicit_directory_command_and_project() {
        let mut settings: Settings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(settings.master_start.is_none());
        let directory = tempfile::tempdir().unwrap();
        settings.master_start = Some(crate::master_start::Settings {
            cwd: directory.path().into(),
            command: vec!["omp-master".into()],
        });
        assert!(validate(&settings).is_err());
        settings.master_project = "master".into();
        validate(&settings).unwrap();
        settings.master_start.as_mut().unwrap().command.clear();
        assert!(validate(&settings).is_err());
        for value in [
            serde_json::json!({"command":["omp-master"]}),
            serde_json::json!({"cwd":directory.path()}),
            serde_json::json!({"cwd":directory.path(),"command":["omp-master"],"prompt":"not allowed"}),
        ] {
            assert!(
                serde_json::from_value::<Settings>(
                    serde_json::json!({"master_project":"master","master_start":value})
                )
                .is_err()
            );
        }
    }
}
