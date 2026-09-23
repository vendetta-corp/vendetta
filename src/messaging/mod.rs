mod photo_cache;
mod questions;
mod replies;
pub(crate) mod router;
pub(crate) mod telegram;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

const QUESTION_REPLY_PREFIX: &str = "Muxscope question reply:\n";
const QUESTION_PREFIX: &str = "Muxscope question:\n";

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub socket: Option<PathBuf>,
    pub master_project: String,
    pub telegram: Option<TelegramSettings>,
    pub(crate) transcription: Option<crate::transcription::Settings>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelegramSettings {
    pub owner_id: i64,
    pub token_env: Option<String>,
    pub pass_item: Option<String>,
}

pub fn validate(settings: &Settings) -> Result<()> {
    if let Some(transcription) = &settings.transcription {
        crate::transcription::validate(transcription)?;
    }
    if let Some(telegram) = &settings.telegram {
        ensure!(
            settings
                .socket
                .as_ref()
                .is_some_and(|path| path.is_absolute()),
            "messaging.socket must be an absolute tmux socket path"
        );
        ensure!(
            telegram.owner_id > 0,
            "messaging.telegram.owner_id must be positive"
        );
        ensure!(
            telegram.token_env.is_some() != telegram.pass_item.is_some(),
            "Configure exactly one of messaging.telegram.token_env or pass_item"
        );
        if let Some(name) = &telegram.token_env {
            ensure!(
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "Invalid messaging Telegram token environment variable"
            );
        }
        if let Some(item) = &telegram.pass_item {
            let pieces: Vec<_> = item
                .strip_prefix("pass://")
                .unwrap_or_default()
                .split('/')
                .collect();
            ensure!(
                pieces.len() == 2
                    && pieces
                        .iter()
                        .all(|part| !part.is_empty() && !part.chars().any(char::is_whitespace)),
                "messaging.telegram.pass_item must identify one Proton Pass item"
            );
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Destination {
    pub channel: String,
    pub thread: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Incoming {
    pub sequence: i64,
    pub destination: Destination,
    /// The adapter verifies the configured owner's identity and allowed chat context.
    pub authorized: bool,
    /// None when this update carries a photo, voice note, or question-button callback.
    pub text: Option<String>,
    /// Exact bot-authored question prompt being replied to, verified by the adapter.
    pub reply_to: Option<String>,
    pub photo: Option<RemotePhoto>,
    pub voice: Option<RemoteVoice>,
    /// Replied-to voice note, verified as owner-authored in the same chat/topic.
    pub reply_voice: Option<RemoteVoice>,
    /// Replied-to image and caption, verified as owner- or this-bot-authored in the same chat/topic.
    pub reply_photo: Option<ReplyPhoto>,
    pub callback: Option<Callback>,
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

pub(crate) trait Transport: Send {
    fn platform(&self) -> &str;
    fn account(&self) -> &str;
    fn owner(&self) -> &str;
    fn poll(&mut self, offset: Option<i64>) -> Result<Vec<Incoming>>;
    fn create(&mut self, name: &str) -> Result<Destination>;
    fn rename(&mut self, destination: &Destination, name: &str) -> Result<()>;
    fn delete_topic(&mut self, destination: &Destination) -> Result<()>;
    fn render(&self, text: &str, format: Format) -> Result<Vec<Rendered>>;
    fn render_progress(&self, text: &str) -> Result<Rendered>;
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
    health: Arc<AtomicU8>,
    thread: Option<JoinHandle<()>>,
}

impl Runtime {
    pub(crate) fn start(settings: Settings, directory: PathBuf) -> Result<Option<Self>> {
        validate(&settings)?;
        let Some(config) = settings.telegram else {
            return Ok(None);
        };
        let socket = settings.socket.expect("validated messaging socket");
        let stop = Arc::new(AtomicBool::new(false));
        let health = Arc::new(AtomicU8::new(0));
        let shutdown = stop.clone();
        let status = health.clone();
        let thread = thread::Builder::new()
            .name("messaging".into())
            .spawn(move || {
                while !shutdown.load(Ordering::Acquire) {
                    let connected = (|| -> Result<router::Router> {
                        let transport = telegram::Telegram::connect(&config, shutdown.clone())?;
                        let path = directory.join(format!(
                            "messaging-{}-{}-{}.json",
                            transport.platform(), transport.account(), transport.owner()
                        ));
                        let control = crate::mcp_control::Control::new(
                            crate::tmux::Tmux::new(Some(socket.clone()))?
                        );
                        let transcriber = settings.transcription.as_ref()
                            .map(crate::transcription::create).transpose()?;
                        router::Router::new(path, control, Box::new(transport),
                            settings.master_project.clone(), shutdown.clone(), transcriber)
                    })();
                    match connected {
                        Ok(mut router) => {
                            while !shutdown.load(Ordering::Acquire) {
                                let next = if router.tick().is_ok() { 1 } else { 2 };
                                if status.swap(next, Ordering::Release) != next && next == 2 {
                                    eprintln!("Messaging unavailable or blocked; preserving delivery checkpoints");
                                }
                                thread::park_timeout(Duration::from_millis(500));
                            }
                        }
                        Err(_) => {
                            if status.swap(2, Ordering::Release) != 2 {
                                eprintln!("Messaging connection or state unavailable; check credentials and private messaging state");
                            }
                            thread::park_timeout(Duration::from_secs(5));
                        }
                    }
                }
            })?;
        Ok(Some(Self {
            stop,
            health,
            thread: Some(thread),
        }))
    }

    pub(crate) fn status(&self) -> &str {
        match self.health.load(Ordering::Acquire) {
            0 => "starting",
            1 => "running",
            _ => "unavailable or blocked",
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}
