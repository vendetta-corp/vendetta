//! The Discord adapter: one bot, the owner, a private control channel, and a private category of conversation channels per project.

use super::{
    Callback, Destination, DiscordSettings, Format, HistoryCursor, Incoming, Lost, RenameOutcome,
    Rendered, ReplyPhoto, ReplyText, StatusCreateOutcome, Transport,
};
use super::{discord_components as components, presentation};
pub(crate) use crate::{RateLimited, RejectedScope};
use anyhow::{Result, anyhow, bail, ensure};
use vendetta_media::{Image, MAX_IMAGE_BYTES, RemotePhoto, RemoteVoice};
use vendetta_transcription::{Audio, MAX_AUDIO_BYTES};

/// A voice message's reported size within Discord's own upload ceiling is
/// kept; past what Vendetta transcribes, the router tells the owner.
const MAX_VOICE_REFERENCE: usize = 500 * 1024 * 1024;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet, VecDeque, hash_map::RandomState},
    hash::BuildHasher,
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

mod attachments;
mod channels;
#[path = "discord_gateway.rs"]
mod gateway;
mod inbound;
mod payload;
#[path = "discord_rendering.rs"]
mod rendering;
mod status;
mod transport;

pub(crate) use inbound::callback_data;

const HTTP_TIMEOUT: Duration = Duration::from_secs(8);
/// The largest linked document a reply sends: Discord's upload limit for a
/// server without boosts.
const MAX_REPLY_FILE_BYTES: u64 = 10 * 1024 * 1024;
const FILE_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_RESPONSE: u64 = 2 * 1024 * 1024;
const MAX_POLL: usize = 16;
const MAX_FILES: usize = 64;
const MAX_CALLBACKS: usize = 64;
const MEMORY_LIFETIME: Duration = Duration::from_secs(14 * 60);
/// A voice message's reference outlives its failure notice's Retry, an hour.
const VOICE_LIFETIME: Duration = Duration::from_secs(65 * 60);
const MAX_CONTENT: usize = 2000;
const MAX_RETRY_AFTER: Duration = Duration::from_secs(3);
const UNKNOWN_RATE_LIMIT_DELAY: Duration = Duration::from_secs(60);
const HISTORY_INTERVAL: Duration = Duration::from_secs(1);
/// Discord's message flag for a message that notifies no one.
const SUPPRESS_NOTIFICATIONS: u64 = 1 << 12;
const MAX_DIRTY: usize = 64;
const VIEW_CHANNEL: u64 = 1 << 10;

#[derive(Debug)]
struct MissingStatus;

impl std::fmt::Display for MissingStatus {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Discord status message is absent")
    }
}

impl std::error::Error for MissingStatus {}

struct FileReference {
    url: String,
    unique_id: String,
    size: Option<u64>,
    mime: Option<String>,
    duration: Option<u32>,
    expires: Instant,
}

struct Interaction {
    token: String,
    destination: Destination,
    message_id: String,
    view_action: Option<(String, String)>,
    expires: Instant,
}

struct PrivateView {
    token: String,
    expires: Instant,
    receipt: Value,
}

struct Content {
    text: Option<String>,
    photo: Option<RemotePhoto>,
    voice: Option<RemoteVoice>,
}

// Credentials, signed CDN URLs, callback tokens, and downloaded content are never serialized.
pub(crate) struct Discord {
    agent: ureq::Agent,
    token: String,
    bot: String,
    account: String,
    ownership_topic: String,
    owner: String,
    guild: String,
    category: String,
    channel: String,
    stop: Arc<AtomicBool>,
    gateway: Option<gateway::Gateway>,
    raw: VecDeque<Value>,
    pending: VecDeque<Incoming>,
    next_sequence: i64,
    dirty: VecDeque<String>,
    sweep_index: usize,
    prefer_dirty: bool,
    next_history: Instant,
    files: HashMap<String, FileReference>,
    interactions: HashMap<String, Interaction>,
    views: HashMap<String, PrivateView>,
    view_feedback: HashMap<String, Instant>,
    nonce: u64,
    next_file: u64,
    status_mode: Cell<bool>,
    status_after: Cell<Option<Instant>>,
    status_suspended: Cell<bool>,
    /// The channels of muted agents, whose messages arrive without a sound.
    muted: HashSet<String>,
    /// What is sent now belongs to a quiet turn.
    quiet: bool,
    /// What is sent now is an approval: it sounds even in a muted chat.
    alerting: bool,
    /// The newest message seen in each channel, sent or received: snowflakes
    /// grow with time.
    newest: std::cell::RefCell<HashMap<String, u64>>,
    /// A final reply's linked documents, checked and sent as files.
    reply_files: vendetta_chat_router::linked_files::LinkedFiles,
    #[cfg(test)]
    endpoint: Option<String>,
    #[cfg(test)]
    request_timeout: Duration,
}

impl Discord {
    pub(crate) fn connect(settings: &DiscordSettings, stop: Arc<AtomicBool>) -> Result<Self> {
        check_stop(&stop)?;
        let token = settings.token.load(&stop)?;
        #[cfg(test)]
        if let Ok(api) = std::env::var("VENDETTA_CHAT_SAVED_API") {
            return Self::connect_for_test(settings, stop, &api, &token);
        }
        let mut client = Self::new(settings, token, stop)?;
        client.verify_identity()?;
        let response = client.request("GET", "/gateway/bot", None, true)?;
        let url = response["url"]
            .as_str()
            .filter(|url| {
                url.strip_prefix("wss://").is_some_and(|rest| {
                    rest == "gateway.discord.gg" || rest == "gateway.discord.gg/"
                })
            })
            .ok_or_else(|| anyhow!("Discord returned an invalid Gateway URL"))?;
        client.gateway = Some(gateway::Gateway::start(
            url.to_owned(),
            client.token.clone(),
            client.stop.clone(),
            client.owner.clone(),
            client.guild.clone(),
        )?);
        Ok(client)
    }

    fn new(settings: &DiscordSettings, token: String, stop: Arc<AtomicBool>) -> Result<Self> {
        ensure!(
            snowflake(&settings.owner_id)
                && snowflake(&settings.guild_id)
                && snowflake(&settings.category_id)
                && snowflake(&settings.channel_id),
            "Discord owner, guild, category, and channel IDs must be canonical positive numeric IDs"
        );
        ensure!(
            settings.category_id != settings.channel_id,
            "Discord category and control channel IDs must be distinct"
        );
        ensure!(safe_token(&token), "Invalid Discord bot credential");
        Ok(Self {
            agent: vendetta_http::agent(vendetta_http::strict_for(HTTP_TIMEOUT, true)),
            token,
            bot: String::new(),
            account: String::new(),
            ownership_topic: String::new(),
            owner: settings.owner_id.clone(),
            guild: settings.guild_id.clone(),
            category: settings.category_id.clone(),
            channel: settings.channel_id.clone(),
            stop,
            gateway: None,
            raw: VecDeque::new(),
            pending: VecDeque::new(),
            next_sequence: 0,
            dirty: VecDeque::new(),
            sweep_index: 0,
            prefer_dirty: true,
            next_history: Instant::now(),
            files: HashMap::new(),
            interactions: HashMap::new(),
            views: HashMap::new(),
            view_feedback: HashMap::new(),
            nonce: RandomState::new().hash_one(0_u8),
            next_file: 0,
            status_mode: Cell::new(false),
            status_after: Cell::new(None),
            status_suspended: Cell::new(false),
            newest: Default::default(),
            muted: HashSet::new(),
            quiet: false,
            alerting: false,
            reply_files: vendetta_chat_router::linked_files::LinkedFiles::new(MAX_REPLY_FILE_BYTES),
            #[cfg(test)]
            endpoint: None,
            #[cfg(test)]
            request_timeout: HTTP_TIMEOUT,
        })
    }

    #[cfg(test)]
    pub(crate) fn connect_for_test(
        settings: &DiscordSettings,
        stop: Arc<AtomicBool>,
        api_base: &str,
        token: &str,
    ) -> Result<Self> {
        let address = api_base
            .strip_prefix("http://")
            .and_then(|address| address.parse::<std::net::SocketAddr>().ok())
            .filter(|address| address.ip().is_loopback())
            .ok_or_else(|| anyhow!("Discord test endpoint must be a loopback address"))?;
        let mut client = Self::new(settings, token.to_owned(), stop)?;
        client.use_endpoint(Some(format!("http://{address}")));
        client.verify_identity()?;
        Ok(client)
    }

    /// Points the client at a loopback test endpoint, reached over plain
    /// HTTP and never through a proxy.
    #[cfg(test)]
    fn use_endpoint(&mut self, endpoint: Option<String>) {
        if endpoint.is_some() {
            self.agent = vendetta_http::agent(vendetta_http::strict_for(HTTP_TIMEOUT, false));
        }
        self.endpoint = endpoint;
    }

    #[cfg(test)]
    pub(crate) fn push_event_for_test(&mut self, event: Value) {
        self.raw.push_back(event);
    }

    fn verify_identity(&mut self) -> Result<()> {
        let identity = self.request("GET", "/users/@me", None, true)?;
        let bot = identity["id"]
            .as_str()
            .filter(|id| snowflake(id))
            .ok_or_else(|| anyhow!("Discord returned an invalid bot identity"))?;
        ensure!(
            identity["bot"] == true && bot != self.owner,
            "Discord credential must identify a bot distinct from the owner"
        );
        self.bot = bot.to_owned();
        self.account = format!(
            "channels:{}:{}:{}:{}:{}",
            self.bot, self.owner, self.guild, self.category, self.channel
        );
        self.ownership_topic = format!("vendetta:{}", self.account);
        self.pin_scope()?;
        Ok(())
    }
}

fn check_stop(stop: &AtomicBool) -> Result<()> {
    if stop.load(Ordering::Relaxed) {
        return Err(stopped());
    }
    Ok(())
}

/// A stop came before the request, or left one that sends nothing: it can be made again.
fn stopped() -> anyhow::Error {
    let refused = crate::Refused {
        retry_after: Some(Duration::ZERO),
    };
    anyhow::Error::new(refused).context("Discord operation stopped")
}

/// A Discord ID: a positive 64-bit number, no leading zero.
pub(crate) fn snowflake(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 20
        && !value.starts_with('0')
        && value.bytes().all(|byte| byte.is_ascii_digit())
        && value.parse::<u64>().is_ok()
}

fn safe_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 512
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

#[cfg(test)]
mod tests;
