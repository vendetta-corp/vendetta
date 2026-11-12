use super::{
    Callback, Destination, DiscordSettings, Format, HistoryCursor, Incoming, RemotePhoto,
    RemoteVoice, RenameOutcome, Rendered, ReplyPhoto, ReplyText, StatusCreateOutcome, Transport,
};
use super::{discord_components as components, presentation};
use anyhow::{Result, anyhow, bail, ensure};
use muxscope_media::{Image, MAX_IMAGE_BYTES};
use muxscope_transcription::{Audio, MAX_AUDIO_BYTES};

/// A voice message's reported size within Discord's own upload ceiling is
/// kept; past what Muxscope transcribes, the router tells the owner.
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
    thread,
    time::{Duration, Instant},
};

#[path = "discord_gateway.rs"]
mod gateway;
#[path = "discord_rendering.rs"]
mod rendering;

const HTTP_TIMEOUT: Duration = Duration::from_secs(8);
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
struct RejectedScope(&'static str);

impl std::fmt::Display for RejectedScope {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for RejectedScope {}

#[derive(Debug)]
struct RateLimited(Duration);

impl std::fmt::Display for RateLimited {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Discord rate limited; bounded retry unavailable")
    }
}

impl std::error::Error for RateLimited {}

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
    #[cfg(test)]
    endpoint: Option<String>,
    #[cfg(test)]
    request_timeout: Duration,
}

impl Discord {
    pub(crate) fn connect(settings: &DiscordSettings, stop: Arc<AtomicBool>) -> Result<Self> {
        check_stop(&stop)?;
        let token = settings.token.load(&stop)?;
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
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .https_only(true)
            .max_redirects(0)
            .timeout_global(Some(HTTP_TIMEOUT))
            .max_response_header_size(16 * 1024)
            // Never let a stale pooled connection replay a mutation.
            .max_idle_connections(0)
            .build();
        Ok(Self {
            agent: ureq::Agent::new_with_config(config),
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
            muted: HashSet::new(),
            quiet: false,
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
        client.endpoint = Some(format!("http://{address}"));
        client.verify_identity()?;
        Ok(client)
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
        self.ownership_topic = format!("muxscope:{}", self.account);
        self.pin_scope()?;
        Ok(())
    }

    fn endpoint(&self) -> &str {
        #[cfg(test)]
        if let Some(endpoint) = &self.endpoint {
            return endpoint;
        }
        "https://discord.com/api/v10"
    }

    fn timeout(&self) -> Duration {
        #[cfg(test)]
        {
            self.request_timeout
        }
        #[cfg(not(test))]
        {
            HTTP_TIMEOUT
        }
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        payload: Option<&Value>,
        authenticated: bool,
    ) -> Result<Value> {
        self.request_inner(method, path, payload, authenticated, false)
    }

    fn request_inner(
        &self,
        method: &str,
        path: &str,
        payload: Option<&Value>,
        authenticated: bool,
        missing_status: bool,
    ) -> Result<Value> {
        ensure!(
            !self.status_mode.get() || !self.status_suspended.get(),
            "Discord cosmetic rate-limit deadline is unrepresentable"
        );
        if self.status_mode.get()
            && let Some(until) = self.status_after.get()
            && until > Instant::now()
        {
            return Err(RateLimited(until.saturating_duration_since(Instant::now())).into());
        }
        let deadline = Instant::now() + self.timeout();
        let url = format!("{}{path}", self.endpoint());
        let authorization = format!("Bot {}", self.token);
        let mut retried = None;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            check_stop(&self.stop).map_err(|error| match retried {
                Some(delay) => RateLimited(delay).into(),
                None => error,
            })?;
            if remaining.is_zero() {
                return Err(match retried {
                    Some(delay) => RateLimited(delay).into(),
                    None => anyhow!("Discord operation deadline exceeded"),
                });
            }
            let response = if matches!(method, "GET" | "DELETE") {
                let request = if method == "GET" {
                    self.agent.get(&url)
                } else {
                    self.agent.delete(&url)
                };
                let request = if authenticated {
                    request.header("Authorization", &authorization)
                } else {
                    request
                };
                let request = request
                    .header("User-Agent", "Muxscope (Discord messaging, 0.1)")
                    .config()
                    .timeout_global(Some(remaining));
                #[cfg(test)]
                let request = if self.endpoint.is_some() {
                    request.https_only(false).proxy(None)
                } else {
                    request
                };
                request.build().call()
            } else {
                ensure!(
                    matches!(method, "POST" | "PATCH" | "PUT"),
                    "Invalid Discord HTTP method"
                );
                let request = if method == "POST" {
                    self.agent.post(&url)
                } else if method == "PUT" {
                    self.agent.put(&url)
                } else {
                    self.agent.patch(&url)
                };
                let request = if authenticated {
                    request.header("Authorization", &authorization)
                } else {
                    request
                };
                let request = request
                    .header("User-Agent", "Muxscope (Discord messaging, 0.1)")
                    .config()
                    .timeout_global(Some(remaining));
                #[cfg(test)]
                let request = if self.endpoint.is_some() {
                    request.https_only(false).proxy(None)
                } else {
                    request
                };
                request.build().send_json(payload.unwrap_or(&Value::Null))
            };
            if self.status_mode.get() {
                // Successful rate headers describe only that route's bucket,
                // not a global cooldown. Actual 429 responses are handled below.
                if missing_status
                    && response
                        .as_ref()
                        .is_ok_and(|response| response.status().as_u16() == 404)
                {
                    return Err(MissingStatus.into());
                }
                let result = self.response(response);
                if let Err(error) = &result {
                    let delay = error
                        .downcast_ref::<RateLimited>()
                        .map(|limited| limited.0)
                        .unwrap_or(Duration::from_secs(5));
                    self.defer_status(delay);
                }
                return result;
            }
            if let Some(result) = self.response_with_retry(response, &mut retried, deadline)? {
                return Ok(result);
            }
        }
    }

    fn response_with_retry(
        &self,
        response: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
        retried: &mut Option<Duration>,
        deadline: Instant,
    ) -> Result<Option<Value>> {
        match self.response(response) {
            Ok(value) => Ok(Some(value)),
            Err(error) => {
                let Some(RateLimited(delay)) = error.downcast_ref::<RateLimited>() else {
                    return Err(error);
                };
                if retried.is_some()
                    || *delay > MAX_RETRY_AFTER
                    || Instant::now() + *delay >= deadline
                {
                    return Err(error);
                }
                let until = Instant::now() + *delay;
                while Instant::now() < until {
                    if self.stop.load(Ordering::Relaxed) {
                        return Err(error);
                    }
                    thread::sleep(
                        until
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_millis(25)),
                    );
                }
                *retried = Some(*delay);
                Ok(None)
            }
        }
    }

    fn response(
        &self,
        response: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<Value> {
        let mut response =
            response.map_err(|_| anyhow!("Discord transport failure; outcome may be uncertain"))?;
        let status = response.status().as_u16();
        if status == 429 {
            let header_delay = response.headers().get("retry-after").map(|header| {
                header
                    .to_str()
                    .ok()
                    .and_then(|text| text.parse::<f64>().ok())
                    .and_then(retry_duration)
            });
            let envelope: Option<Value> = response
                .body_mut()
                .with_config()
                .limit(MAX_RESPONSE)
                .read_json()
                .ok();
            let delay = envelope
                .as_ref()
                .and_then(|envelope| envelope["retry_after"].as_f64().and_then(retry_duration));
            let valid_envelope = envelope
                .as_ref()
                .is_some_and(|envelope| envelope["global"].is_boolean());
            // An explicit 429 rejects the mutation even if its body or retry
            // metadata is unreadable. Defer conservatively; never replay it
            // immediately or misclassify that rejection as an uncertain write.
            let delay = match (delay, header_delay) {
                (Some(delay), None) if valid_envelope => delay,
                (Some(delay), Some(Some(header))) if valid_envelope => delay.max(header),
                (delay, header) => delay
                    .unwrap_or(UNKNOWN_RATE_LIMIT_DELAY)
                    .max(header.flatten().unwrap_or(UNKNOWN_RATE_LIMIT_DELAY))
                    .max(UNKNOWN_RATE_LIMIT_DELAY),
            };
            return Err(RateLimited(delay).into());
        }
        if matches!(status, 403 | 404) {
            return Err(RejectedScope("Discord resource is missing or inaccessible").into());
        }
        ensure!(
            (200..300).contains(&status),
            "Discord HTTP failure ({status}); not retried; outcome may be uncertain"
        );
        if status == 204 {
            return Ok(Value::Null);
        }
        response
            .body_mut()
            .with_config()
            .limit(MAX_RESPONSE)
            .read_json()
            .map_err(|_| anyhow!("Discord invalid or oversized response; outcome may be uncertain"))
    }

    fn check_private(&self, metadata: &Value) -> Result<()> {
        let overwrites = metadata["permission_overwrites"]
            .as_array()
            .ok_or(RejectedScope(
                "Discord channel permission overwrites are missing or malformed",
            ))?;
        let mut seen = std::collections::HashSet::with_capacity(overwrites.len());
        let (mut everyone, mut owner, mut bot) = (false, false, false);
        for overwrite in overwrites {
            let id = overwrite["id"]
                .as_str()
                .filter(|id| snowflake(id))
                .ok_or(RejectedScope(
                    "Discord permission overwrite identity is malformed",
                ))?;
            let kind =
                overwrite["type"]
                    .as_u64()
                    .filter(|kind| *kind <= 1)
                    .ok_or(RejectedScope(
                        "Discord permission overwrite type is malformed",
                    ))?;
            let allow = permission_bits(&overwrite["allow"])?;
            let deny = permission_bits(&overwrite["deny"])?;
            ensure!(
                seen.insert((kind, id)) && allow & deny == 0,
                RejectedScope("Discord permission overwrites are duplicate or contradictory")
            );
            if kind == 0 && id == self.guild {
                everyone = deny & VIEW_CHANNEL != 0 && allow & VIEW_CHANNEL == 0;
            } else if kind == 1 && id == self.owner {
                owner = allow & VIEW_CHANNEL != 0 && deny & VIEW_CHANNEL == 0;
            } else if kind == 1 && id == self.bot {
                bot = allow & VIEW_CHANNEL != 0 && deny & VIEW_CHANNEL == 0;
            } else {
                ensure!(
                    allow & VIEW_CHANNEL == 0,
                    RejectedScope("Discord channel permits viewers other than the owner and bot")
                );
            }
        }
        ensure!(
            everyone && owner && bot,
            RejectedScope(
                "Discord channel must deny everyone and explicitly allow the owner and bot"
            )
        );
        Ok(())
    }

    fn pin_scope(&self) -> Result<(Value, Value)> {
        let category = self.request("GET", &format!("/channels/{}", self.category), None, true)?;
        ensure!(
            category["id"] == self.category
                && category["guild_id"] == self.guild
                && category["type"] == 4,
            RejectedScope("Discord configured category is not the exact guild category")
        );
        self.check_private(&category)?;
        let control = self.request("GET", &format!("/channels/{}", self.channel), None, true)?;
        ensure!(
            control["id"] == self.channel
                && control["guild_id"] == self.guild
                && control["type"] == 0
                && control["parent_id"] == self.category,
            RejectedScope("Discord control channel is not the exact text channel in the category")
        );
        self.check_private(&control)?;
        Ok((category, control))
    }

    fn check_group_id(&self, id: &str) -> Result<()> {
        ensure!(
            snowflake(id) && id != self.category && id != self.channel,
            RejectedScope("Invalid Discord project category ID")
        );
        Ok(())
    }

    fn check_group(&self, metadata: &Value, id: &str) -> Result<()> {
        self.check_group_id(id)?;
        ensure!(
            metadata["id"] == id && metadata["guild_id"] == self.guild && metadata["type"] == 4,
            RejectedScope("Discord project category does not match its exact guild scope")
        );
        self.check_private(metadata)
    }

    fn pin_group(&self, id: &str) -> Result<Value> {
        self.check_group_id(id)?;
        let metadata = self.request("GET", &format!("/channels/{id}"), None, true)?;
        self.check_group(&metadata, id)?;
        Ok(metadata)
    }

    fn check_destination(&self, destination: &Destination) -> Result<()> {
        ensure!(
            destination.channel == self.channel,
            RejectedScope("Discord destination is outside the configured control channel")
        );
        match (&destination.thread, &destination.group) {
            (None, None) => Ok(()),
            (Some(id), Some(group)) => {
                self.check_group_id(group)?;
                ensure!(
                    snowflake(id) && id != &self.channel && id != &self.category && id != group,
                    RejectedScope("Invalid Discord conversation channel ID")
                );
                Ok(())
            }
            _ => Err(
                RejectedScope("Discord destination has no exact project category binding").into(),
            ),
        }
    }

    fn check_conversation(&self, metadata: &Value, id: &str, group: &str) -> Result<()> {
        self.check_group_id(group)?;
        ensure!(
            snowflake(id)
                && id != self.channel
                && id != self.category
                && id != group
                && metadata["id"] == id
                && metadata["guild_id"] == self.guild
                && metadata["parent_id"] == group
                && metadata["type"] == 0
                && metadata["topic"] == self.ownership_topic,
            RejectedScope("Discord conversation channel does not match its exact ownership scope")
        );
        self.check_private(metadata)
    }

    fn pin(&self, destination: &Destination, require_conversation: bool) -> Result<String> {
        self.pin_metadata(destination, require_conversation)?;
        Ok(destination
            .thread
            .as_ref()
            .unwrap_or(&destination.channel)
            .clone())
    }

    fn pin_metadata(&self, destination: &Destination, require_conversation: bool) -> Result<Value> {
        self.check_destination(destination)?;
        ensure!(
            !require_conversation || destination.thread.is_some(),
            RejectedScope("Discord conversation operation cannot target the control channel")
        );
        let (_, control) = self.pin_scope()?;
        let Some(id) = &destination.thread else {
            return Ok(control);
        };
        let group = destination
            .group
            .as_deref()
            .expect("conversation group was checked");
        self.pin_group(group)?;
        // The router supplies recorded outbound bindings; poll filters inbound
        // IDs against that same state. A matching topic alone never adopts a channel.
        let metadata = self.request("GET", &format!("/channels/{id}"), None, true)?;
        self.check_conversation(&metadata, id, group)?;
        Ok(metadata)
    }

    fn check_message(
        &self,
        message: &Value,
        channel: &str,
        expected: Option<&str>,
    ) -> Result<String> {
        let id = message["id"]
            .as_str()
            .filter(|id| snowflake(id))
            .ok_or(RejectedScope(
                "Discord invalid message receipt; outcome may be uncertain",
            ))?;
        ensure!(
            expected.is_none_or(|expected| id == expected)
                && message["channel_id"] == channel
                && message
                    .get("guild_id")
                    .is_none_or(|guild| guild == &self.guild)
                && message["author"]["id"] == self.bot
                && message["author"]["bot"] == true
                && message.get("webhook_id").is_none(),
            RejectedScope(
                "Discord message is not an exact bot-authored receipt; outcome may be uncertain"
            )
        );
        Ok(id.to_owned())
    }

    fn pin_message(&self, channel: &str, id: &str) -> Result<Value> {
        ensure!(snowflake(id), RejectedScope("Invalid Discord message ID"));
        let message = self.request(
            "GET",
            &format!("/channels/{channel}/messages/{id}"),
            None,
            true,
        )?;
        self.check_message(&message, channel, Some(id))?;
        Ok(message)
    }
    fn source_message(&self, destination: &Destination, id: &str) -> Result<Value> {
        let channel = destination
            .thread
            .as_deref()
            .unwrap_or(&destination.channel);
        let Some(view) = self.views.get(id) else {
            return self.pin_message(channel, id);
        };
        ensure!(
            destination == &self.status_root().expect("Discord root")
                && view.expires > Instant::now(),
            RejectedScope("Discord private dashboard view has expired")
        );
        // Only the originating interaction token can read this ephemeral receipt.
        // Never substitute the event's embedded message when Discord cannot read it.
        let message = self.request(
            "GET",
            &format!("/webhooks/{}/{}/messages/{id}", self.bot, view.token),
            None,
            false,
        )?;
        self.check_view(&message, Some(id))?;
        ensure!(
            canonical_status(&message, &self.guild)?
                == canonical_status(&view.receipt, &self.guild)?,
            RejectedScope("Discord private dashboard source changed")
        );
        Ok(message)
    }

    fn check_view(&self, message: &Value, expected: Option<&str>) -> Result<String> {
        let id = message["id"]
            .as_str()
            .filter(|id| snowflake(id))
            .ok_or(RejectedScope("Invalid Discord private view receipt"))?;
        ensure!(
            expected.is_none_or(|expected| expected == id)
                && message["channel_id"] == self.channel
                && message
                    .get("guild_id")
                    .is_none_or(|guild| guild == &self.guild)
                && message["author"]["id"] == self.bot
                && message["author"]["bot"] == true
                && message
                    .get("webhook_id")
                    .is_none_or(|webhook| webhook == &self.bot)
                && message
                    .get("application_id")
                    .is_none_or(|app| app == &self.bot)
                && message["flags"]
                    .as_u64()
                    .is_some_and(|flags| flags & (components::FLAG | 64) == (components::FLAG | 64))
                && status_marker(message) == Some(components::VIEW_MARKER),
            RejectedScope("Discord private view identity is unconfirmed")
        );
        canonical_status(message, &self.guild)?;
        Ok(id.to_owned())
    }

    /// A new message into a muted agent's channel, or of a quiet turn,
    /// arrives without a sound.
    fn quiet(&self, payload: &mut Value, channel: &str) {
        if self.quiet || self.muted.contains(channel) {
            payload["flags"] =
                json!(payload["flags"].as_u64().unwrap_or(0) | SUPPRESS_NOTIFICATIONS);
        }
    }

    fn payload(&self, message: &Rendered, buttons: bool) -> Result<Value> {
        let mut payload = native_payload(&message.payload, ControlKind::None, &self.guild)?;
        if let Some(markup) = message.payload.get("reply_markup") {
            ensure!(buttons, "Discord progress cannot contain question controls");
            let rows = rendering::components(markup)?;
            let rows = rows
                .as_array()
                .ok_or_else(|| anyhow!("Invalid question rows"))?;
            let children = payload["components"]
                .as_array_mut()
                .expect("validated components");
            if children.len() == 1 && children[0]["type"] == 17 {
                children[0]["components"]
                    .as_array_mut()
                    .expect("validated container")
                    .extend(rows.iter().cloned());
            } else {
                children.extend(rows.iter().cloned());
            }
            payload = native_payload(&payload, ControlKind::Question, &self.guild)?;
        }
        Ok(payload)
    }

    fn defer_status(&self, delay: Duration) {
        match Instant::now().checked_add(delay) {
            Some(until) => self
                .status_after
                .set(self.status_after.get().max(Some(until))),
            None => self.status_suspended.set(true),
        }
    }

    fn status_operation<T>(&self, operation: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        ensure!(
            !self.status_suspended.get(),
            "Discord cosmetic rate-limit deadline is unrepresentable"
        );
        self.status_mode.set(true);
        let result = operation(self);
        self.status_mode.set(false);
        result
    }

    fn status_payload(&self, message: &Rendered) -> Result<Value> {
        ensure!(
            message.payload["_muxscope_status"] == true,
            "Untrusted Discord status payload"
        );
        canonical_status(&message.payload, &self.guild)
    }

    fn expire_memory(&mut self) {
        let now = Instant::now();
        self.files.retain(|_, file| file.expires > now);
        self.interactions
            .retain(|_, interaction| interaction.expires > now);
        self.views.retain(|_, view| view.expires > now);
        self.view_feedback.retain(|_, expires| *expires > now);
    }

    fn reject_view(&mut self, id: &str, token: &str) {
        if self.view_feedback.contains_key(id) || self.view_feedback.len() >= MAX_CALLBACKS {
            return;
        }
        // Read-only feedback is allowed only after owner/guild/application/root admission.
        // Consume before the attempt, including malformed/unknown HTTP outcomes.
        self.view_feedback
            .insert(id.to_owned(), Instant::now() + MEMORY_LIFETIME);
        let mut payload = components::message(vec![components::text(
            "This dashboard view has expired or could not be verified. Open a fresh view from the pinned control dashboard."
        )]).payload;
        payload["flags"] = json!(components::FLAG | 4 | 64);
        let _ = self.request(
            "POST",
            &format!("/webhooks/{}/{token}", self.bot),
            Some(&payload),
            false,
        );
    }

    fn remember_file(
        &mut self,
        attachment: &Value,
        channel: &str,
        voice: bool,
    ) -> Option<(String, String, u64, Option<u32>)> {
        let attachment_id = attachment["id"].as_str().filter(|id| snowflake(id))?;
        let url = attachment["url"]
            .as_str()
            .filter(|url| valid_cdn_url(url, channel, attachment_id))?;
        let mime = attachment["content_type"]
            .as_str()?
            .split(';')
            .next()?
            .trim();
        let limit = if voice {
            MAX_VOICE_REFERENCE
        } else {
            MAX_IMAGE_BYTES
        };
        let size = attachment["size"]
            .as_u64()
            .filter(|size| *size > 0 && *size <= limit as u64)?;
        let duration = if voice {
            if !audio_mime(mime) {
                return None;
            }
            // Any length: past the voice limit only its start is transcribed.
            let duration = attachment["duration_secs"].as_f64().filter(|duration| {
                duration.is_finite() && *duration > 0.0 && *duration <= f64::from(u32::MAX)
            })?;
            Some(duration.ceil() as u32)
        } else {
            if !image_mime(mime) || attachment.get("duration_secs").is_some() {
                return None;
            }
            None
        };
        let (id, unique_id) = self.remember_reference(FileReference {
            url: url.to_owned(),
            unique_id: format!("{channel}:{attachment_id}"),
            size: Some(size),
            mime: Some(mime.to_owned()),
            duration,
            expires: Instant::now()
                + if voice {
                    VOICE_LIFETIME
                } else {
                    MEMORY_LIFETIME
                },
        })?;
        Some((id, unique_id, size, duration))
    }

    fn remember_reference(&mut self, reference: FileReference) -> Option<(String, String)> {
        if self.files.len() >= MAX_FILES {
            return None;
        }
        self.next_file = self.next_file.checked_add(1)?;
        let id = format!("d{:016x}:{}", self.nonce, self.next_file);
        let unique_id = reference.unique_id.clone();
        self.files.insert(id.clone(), reference);
        Some((id, unique_id))
    }

    fn content(&mut self, message: &Value, channel: &str, bot: bool) -> Option<Content> {
        if !matches!(message["type"].as_u64(), Some(0 | 19))
            || message.get("webhook_id").is_some()
            || message.get("message_snapshots").is_some()
            || message.get("poll").is_some()
            || message["sticker_items"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
        {
            return None;
        }
        let flags = message.get("flags").map_or(Some(0), Value::as_u64)?;
        let rich = flags & components::FLAG != 0;
        if flags & (1 << 14) != 0 || (rich && !bot) {
            return None;
        }
        let attachments = message["attachments"].as_array()?;
        let gallery = if rich {
            gallery_attachment(message, channel).ok()?
        } else {
            None
        };
        if rich && !attachments.is_empty() && gallery.is_none() {
            return None;
        }
        let content = components::text_content(message).or_else(|| {
            (gallery.is_some()
                && component_nodes(message)
                    .is_some_and(|nodes| nodes.iter().all(|node| node["type"] != 10)))
            .then(String::new)
        })?;
        if content.contains('\0') {
            return None;
        }
        let voice = flags & 8192 != 0;
        if let Some(gallery) = gallery {
            if voice || !valid_cdn_url(gallery.url, channel, gallery.id) {
                return None;
            }
            let (id, unique_id) = self.remember_reference(FileReference {
                url: gallery.url.to_owned(),
                unique_id: format!("{channel}:{}", gallery.id),
                size: gallery.size,
                mime: gallery.mime.map(str::to_owned),
                duration: None,
                expires: Instant::now() + MEMORY_LIFETIME,
            })?;
            return Some(Content {
                text: (!content.is_empty()).then_some(content),
                photo: Some(RemotePhoto {
                    id,
                    unique_id,
                    size: gallery.size,
                }),
                voice: None,
            });
        }
        if attachments.is_empty() && !voice && !content.is_empty() {
            return Some(Content {
                text: Some(content),
                photo: None,
                voice: None,
            });
        }
        if attachments.len() != 1 || (voice && (bot || !content.is_empty())) {
            return None;
        }
        let (id, unique_id, size, duration) =
            self.remember_file(&attachments[0], channel, voice)?;
        if voice {
            Some(Content {
                text: None,
                photo: None,
                voice: Some(RemoteVoice {
                    id,
                    unique_id,
                    size: Some(size),
                    duration: duration?,
                }),
            })
        } else {
            Some(Content {
                text: (!content.is_empty()).then_some(content),
                photo: Some(RemotePhoto {
                    id,
                    unique_id,
                    size: Some(size),
                }),
                voice: None,
            })
        }
    }

    fn decode(
        &mut self,
        event: &Value,
        destination: &Destination,
        pinned: bool,
    ) -> Result<Option<Incoming>> {
        let kind = event["t"].as_str().unwrap_or_default();
        if !matches!(kind, "MESSAGE_CREATE" | "INTERACTION_CREATE") {
            return Ok(None);
        }
        let data = &event["d"];
        let interaction = kind == "INTERACTION_CREATE";
        if data["guild_id"] != self.guild {
            return Ok(None);
        }
        let author = if interaction {
            &data["member"]["user"]
        } else {
            &data["author"]
        };
        if author["id"] != self.owner
            || author["bot"].as_bool().unwrap_or(false)
            || data.get("webhook_id").is_some()
        {
            return Ok(None);
        }
        let Some(channel) = data["channel_id"].as_str().filter(|id| snowflake(id)) else {
            return Ok(None);
        };
        if self.check_destination(destination).is_err()
            || destination
                .thread
                .as_deref()
                .unwrap_or(&destination.channel)
                != channel
        {
            return Ok(None);
        }
        // Only the router's saved binding supplies the project; event metadata cannot adopt one.
        if !pinned {
            match self.pin(destination, false) {
                Ok(_) => {}
                Err(error) if error.is::<RejectedScope>() => return Ok(None),
                Err(error) => return Err(error),
            }
        }
        let mut incoming = Incoming {
            sequence: 0,
            message_id: None,
            destination: destination.clone(),
            authorized: true,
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
            history: None,
            media_group_id: None,
            album_invalid: false,
            album: Vec::new(),
            album_target: None,
            marks: None,
            heard_voice: None,
            expected_agent: None,
            album_size: None,
        };
        if interaction {
            if data["type"] != 3
                || event["_muxscope_ack"] != true
                || data["application_id"] != self.bot
            {
                return Ok(None);
            }
            let Some(id) = data["id"].as_str().filter(|id| snowflake(id)) else {
                return Ok(None);
            };
            let Some(token) = data["token"].as_str().filter(|token| safe_token(token)) else {
                return Ok(None);
            };
            let Some(message_id) = data["message"]["id"].as_str().filter(|id| snowflake(id)) else {
                return Ok(None);
            };
            self.expire_memory();
            if self.view_feedback.contains_key(id) {
                return Ok(None);
            }
            let private = self.views.contains_key(message_id);
            let custom_id = data["data"]["custom_id"].as_str().unwrap_or_default();
            let selected = if matches!(
                custom_id,
                rendering::SELECT_ID | presentation::DASHBOARD_SELECT_ID
            ) && data["data"]["component_type"] == 3
            {
                let Some(values) = data["data"]["values"]
                    .as_array()
                    .filter(|values| values.len() == 1)
                else {
                    return Ok(None);
                };
                values[0].as_str().unwrap_or_default()
            } else if data["data"]["component_type"] == 2 && data["data"].get("values").is_none() {
                custom_id
            } else {
                return Ok(None);
            };
            if !callback_data(selected) || self.interactions.len() >= MAX_CALLBACKS {
                return Ok(None);
            }
            let dashboard = dashboard_callback(selected)
                && destination == &self.status_root().expect("Discord root");
            if !private
                && self
                    .check_message(&data["message"], channel, Some(message_id))
                    .is_err()
            {
                if dashboard {
                    self.reject_view(id, token);
                }
                return Ok(None);
            }
            let message = match self.source_message(destination, message_id) {
                Ok(message) => message,
                Err(_) if dashboard => {
                    self.reject_view(id, token);
                    return Ok(None);
                }
                Err(error) if error.is::<RejectedScope>() => return Ok(None),
                Err(error) => return Err(error),
            };
            if !has_control(&message, custom_id, selected)
                || ((status_callback(selected) || dashboard_callback(selected))
                    && canonical_status(&message, &self.guild).is_err())
                || ((question_callback(selected) || retry_callback(selected))
                    && message["flags"].as_u64().unwrap_or(0) & components::FLAG != 0
                    && native_payload(&message, ControlKind::Question, &self.guild).is_err())
                || (dashboard_callback(selected) && destination.thread.is_some())
                || (private && !dashboard_callback(selected))
            {
                if dashboard {
                    self.reject_view(id, token);
                }
                return Ok(None);
            }
            self.interactions.insert(
                id.to_owned(),
                Interaction {
                    token: token.to_owned(),
                    destination: destination.clone(),
                    message_id: message_id.to_owned(),
                    view_action: dashboard.then(|| (custom_id.to_owned(), selected.to_owned())),
                    expires: Instant::now() + MEMORY_LIFETIME,
                },
            );
            incoming.callback = Some(Callback {
                id: id.to_owned(),
                data: selected.to_owned(),
                message_id: message_id.to_owned(),
            });
        } else {
            if !data["id"].as_str().is_some_and(snowflake)
                || data
                    .get("edited_timestamp")
                    .is_some_and(|value| !value.is_null())
            {
                return Ok(None);
            }
            let Some(content) = self.content(data, channel, false) else {
                return Ok(None);
            };
            if data.get("message_reference").is_some() || data["type"] == 19 {
                let reference = &data["message_reference"];
                let Some(id) = reference["message_id"].as_str().filter(|id| snowflake(id)) else {
                    return Ok(None);
                };
                if reference["channel_id"] != channel
                    || reference
                        .get("guild_id")
                        .is_some_and(|guild| guild != &self.guild)
                    || reference.get("type").is_some_and(|kind| kind != 0)
                    || data["type"] != 19
                {
                    return Ok(None);
                }
                // Missing means Discord did not fetch it; null means deleted.
                // Only retry readonly lookup failures, never send without reply context.
                let fetched;
                let reply = match data.get("referenced_message") {
                    Some(reply) => reply,
                    None => {
                        fetched = match self.request(
                            "GET",
                            &format!("/channels/{channel}/messages/{id}"),
                            None,
                            true,
                        ) {
                            Ok(reply) => reply,
                            Err(error) if error.is::<RejectedScope>() => return Ok(None),
                            Err(error) => return Err(error),
                        };
                        &fetched
                    }
                };
                if reply["id"] != id
                    || reply["channel_id"] != channel
                    || reply
                        .get("guild_id")
                        .is_some_and(|guild| guild != &self.guild)
                    || reply.get("webhook_id").is_some()
                {
                    return Ok(None);
                }
                let bot = reply["author"]["id"] == self.bot && reply["author"]["bot"] == true;
                let owner = reply["author"]["id"] == self.owner
                    && !reply["author"]["bot"].as_bool().unwrap_or(false);
                if !bot && !owner {
                    return Ok(None);
                }
                let Some(replied) = self.content(reply, channel, bot) else {
                    return Ok(None);
                };
                if let Some(voice) = replied.voice {
                    incoming.reply_voice = Some(voice);
                }
                if let Some(photo) = replied.photo {
                    let caption = replied.text.as_deref().map(|text| {
                        if bot {
                            literal_caption(text)
                        } else {
                            text.to_owned()
                        }
                    });
                    incoming.reply_photo = Some(ReplyPhoto { photo, caption });
                }
                if bot
                    && (replied.text.as_deref().is_some_and(question_prompt)
                        || question_controls(reply))
                {
                    incoming.reply_to = Some(id.to_owned());
                } else if incoming.reply_photo.is_none()
                    && incoming.reply_voice.is_none()
                    && let Some(text) = replied.text
                {
                    // Any other replied-to text message is quoted context.
                    incoming.reply_text = Some(ReplyText {
                        text: if bot { literal_caption(&text) } else { text },
                        owner,
                    });
                }
            } else if data.get("referenced_message").is_some() {
                return Ok(None);
            }
            incoming.text = content.text;
            incoming.photo = content.photo;
            incoming.voice = content.voice;
        }
        Ok(Some(incoming))
    }

    fn enqueue(&mut self, mut incoming: Incoming) -> Result<()> {
        incoming.sequence = self.next_sequence;
        self.next_sequence = self
            .next_sequence
            .checked_add(1)
            .filter(|next| *next < i64::MAX)
            .ok_or_else(|| anyhow!("Discord local update sequence exhausted"))?;
        self.pending.push_back(incoming);
        Ok(())
    }

    fn cursor_update(destination: &Destination, message_id: u64) -> Incoming {
        Incoming {
            sequence: 0,
            message_id: None,
            destination: destination.clone(),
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
            marks: None,
            heard_voice: None,
            expected_agent: None,
            album_size: None,
            history: Some(HistoryCursor {
                destination: destination.clone(),
                message_id,
            }),
        }
    }

    fn mark_dirty(&mut self, channel: &str) {
        if self.dirty.len() < MAX_DIRTY && !self.dirty.iter().any(|id| id == channel) {
            self.dirty.push_back(channel.to_owned());
        }
    }

    fn scan_history(
        &mut self,
        destination: &Destination,
        history: &[HistoryCursor],
        limit: usize,
    ) -> Result<()> {
        let metadata = match self.pin_metadata(destination, false) {
            Ok(metadata) => metadata,
            Err(error) if error.is::<RejectedScope>() => return Ok(()),
            Err(error) => return Err(error),
        };
        let channel = destination
            .thread
            .as_deref()
            .unwrap_or(&destination.channel);
        let cursor = history
            .iter()
            .find(|cursor| cursor.destination == *destination);
        let path = match cursor {
            Some(cursor) => {
                ensure!(cursor.message_id > 0, "Invalid Discord history cursor");
                format!(
                    "/channels/{channel}/messages?limit={limit}&after={}",
                    cursor.message_id
                )
            }
            None => format!("/channels/{channel}/messages?limit=1"),
        };
        let response = match self.request("GET", &path, None, true) {
            Ok(response) => response,
            Err(error) if error.is::<RejectedScope>() => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut messages = response
            .as_array()
            .filter(|messages| messages.len() <= if cursor.is_some() { limit } else { 1 })
            .ok_or_else(|| anyhow!("Discord invalid history page"))?
            .iter()
            .map(|message| {
                let id = message["id"]
                    .as_str()
                    .filter(|id| snowflake(id))
                    .and_then(|id| id.parse::<u64>().ok())
                    .ok_or_else(|| anyhow!("Discord invalid history message ID"))?;
                ensure!(
                    message["channel_id"] == channel,
                    "Discord history message does not match its verified channel"
                );
                Ok((id, message))
            })
            .collect::<Result<Vec<_>>>()?;
        // Discord returns the nearest page AFTER the cursor, newest-first.
        // discord.py's history _after_strategy advances to data[0] and reverses
        // the page. Sorting numerically here preserves that oldest-first contract.
        messages.sort_unstable_by_key(|(id, _)| *id);
        if cursor.is_none() {
            let metadata_head = match metadata.get("last_message_id") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_str()
                        .filter(|id| snowflake(id))
                        .and_then(|id| id.parse::<u64>().ok())
                        .ok_or_else(|| anyhow!("Discord invalid channel history head"))?,
                ),
            };
            // Missing READ_MESSAGE_HISTORY also yields an empty page. A known
            // head remains a safe baseline even if that message was deleted.
            let head = messages
                .last()
                .map(|(id, _)| *id)
                .or(metadata_head)
                .unwrap_or_else(|| {
                    channel
                        .parse::<u64>()
                        .expect("pinned channel is a snowflake")
                });
            self.enqueue(Self::cursor_update(destination, head))?;
            // The baseline must be acknowledged before any subsequent read.
            self.mark_dirty(channel);
            return Ok(());
        }
        let cursor = cursor.expect("baseline returned above");
        ensure!(
            messages.windows(2).all(|pair| pair[0].0 < pair[1].0)
                && messages
                    .first()
                    .is_none_or(|(id, _)| *id > cursor.message_id),
            "Discord history page does not advance the cursor"
        );
        if messages.len() == limit {
            self.mark_dirty(channel);
        }
        for (id, message) in messages {
            let mut message = message.clone();
            // REST Message objects normally omit guild_id. The channel was
            // verified above; an explicitly mismatched guild is never normalized.
            if message.get("guild_id").is_none() {
                message["guild_id"] = json!(self.guild);
            }
            let event = json!({"t": "MESSAGE_CREATE", "d": message});
            let receipt = Self::cursor_update(destination, id);
            let incoming = match self.decode(&event, destination, true)? {
                Some(mut incoming) => {
                    incoming.history = receipt.history;
                    incoming
                }
                None => receipt,
            };
            self.enqueue(incoming)?;
        }
        Ok(())
    }

    fn download_file(
        &mut self,
        id: &str,
        unique_id: &str,
        size: Option<u64>,
        duration: Option<u32>,
    ) -> Result<(Vec<u8>, String)> {
        self.expire_memory();
        check_stop(&self.stop)?;
        let file = self
            .files
            .get(id)
            .ok_or_else(|| anyhow!("Discord attachment reference expired or is unavailable"))?;
        ensure!(
            file.unique_id == unique_id && size == file.size && duration == file.duration,
            "Discord attachment reference does not match verified metadata"
        );
        let limit = if duration.is_some() {
            MAX_AUDIO_BYTES
        } else {
            MAX_IMAGE_BYTES
        };
        #[cfg(test)]
        let url = if let Some(endpoint) = &self.endpoint {
            format!("{endpoint}/cdn/{}", unique_id.replace(':', "/"))
        } else {
            file.url.clone()
        };
        #[cfg(not(test))]
        let url = &file.url;
        // The CDN request deliberately has no Authorization header and cannot redirect.
        let request = self
            .agent
            .get(url.as_str())
            .config()
            .timeout_global(Some(self.timeout()));
        #[cfg(test)]
        let request = if self.endpoint.is_some() {
            request.https_only(false).proxy(None)
        } else {
            request
        };
        let mut response = request
            .build()
            .call()
            .map_err(|_| anyhow!("Discord attachment download transport failure"))?;
        ensure!(
            response.status().as_u16() == 200,
            "Discord attachment download HTTP failure"
        );
        let mime = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .and_then(|mime| mime.split(';').next())
            .map(str::trim)
            .filter(|mime| {
                if duration.is_some() {
                    audio_mime(mime)
                } else {
                    image_mime(mime)
                }
            })
            .ok_or_else(|| anyhow!("Discord attachment content type is missing or unsupported"))?;
        ensure!(
            file.mime.as_deref().is_none_or(|expected| mime == expected),
            "Discord attachment content type does not match verified metadata"
        );
        let length = response
            .headers()
            .get("content-length")
            .map(|value| {
                value
                    .to_str()
                    .ok()
                    .and_then(|value| value.parse::<u64>().ok())
                    .filter(|length| {
                        *length > 0
                            && *length <= limit as u64
                            && file.size.is_none_or(|size| *length == size)
                    })
                    .ok_or_else(|| {
                        anyhow!("Discord attachment download size does not match verified metadata")
                    })
            })
            .transpose()?;
        let mime = mime.to_owned();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(limit as u64 + 1)
            .read_to_vec()
            .map_err(|_| anyhow!("Discord attachment download invalid or oversized response"))?;
        check_stop(&self.stop)?;
        ensure!(
            !bytes.is_empty()
                && bytes.len() <= limit
                && file.size.is_none_or(|size| bytes.len() as u64 == size)
                && length.is_none_or(|size| bytes.len() as u64 == size),
            "Discord attachment download size does not match verified metadata"
        );
        Ok((bytes, mime))
    }
}

impl Transport for Discord {
    fn status_root(&self) -> Option<Destination> {
        Some(Destination {
            channel: self.channel.clone(),
            thread: None,
            group: None,
        })
    }

    fn set_quiet(&mut self, quiet: bool) {
        self.quiet = quiet;
    }

    fn set_chats(&mut self, chats: &[super::Chat]) {
        self.muted = chats
            .iter()
            .filter(|chat| chat.muted)
            .filter_map(|chat| chat.destination.thread.clone())
            .collect();
    }

    fn status_link(&self, destination: &Destination, message_id: Option<&str>) -> Option<String> {
        self.check_destination(destination).ok()?;
        if message_id.is_some_and(|id| !snowflake(id)) {
            return None;
        }
        let channel = destination
            .thread
            .as_deref()
            .unwrap_or(&destination.channel);
        let mut link = format!("https://discord.com/channels/{}/{channel}", self.guild);
        if let Some(id) = message_id {
            link.push('/');
            link.push_str(id);
        }
        Some(link)
    }

    // Err is strictly preflight: no POST has been attempted. Once dispatched,
    // only an explicit rate-limit rejection permits another creation attempt.
    fn create_status(
        &mut self,
        destination: &Destination,
        message: &Rendered,
    ) -> Result<StatusCreateOutcome> {
        let desired = self.status_payload(message)?;
        self.status_operation(|this| {
            let channel = this.pin(destination, false)?;
            let mut payload = desired.clone();
            payload["flags"] = json!(components::FLAG | 4 | (1 << 12));
            let receipt = match this.request(
                "POST",
                &format!("/channels/{channel}/messages"),
                Some(&payload),
                true,
            ) {
                Ok(receipt) => receipt,
                Err(error) => {
                    return Ok(match error.downcast_ref::<RateLimited>() {
                        Some(RateLimited(delay)) => {
                            let remaining = this
                                .status_after
                                .get()
                                .map(|until| until.saturating_duration_since(Instant::now()))
                                .unwrap_or_default();
                            StatusCreateOutcome::Deferred((*delay).max(remaining))
                        }
                        None => StatusCreateOutcome::Uncertain,
                    });
                }
            };
            let Ok(id) = this.check_message(&receipt, &channel, None) else {
                return Ok(StatusCreateOutcome::Uncertain);
            };
            if !status_matches(&receipt, &desired, &this.guild) {
                return Ok(StatusCreateOutcome::Uncertain);
            }
            // The router must durably record this ID before any pin operation.
            Ok(StatusCreateOutcome::Created(id))
        })
    }

    fn reconcile_status(
        &mut self,
        destination: &Destination,
        message_id: &str,
        message: &Rendered,
    ) -> Result<bool> {
        ensure!(
            snowflake(message_id),
            RejectedScope("Invalid Discord status message ID")
        );
        let desired = self.status_payload(message)?;
        self.status_operation(|this| {
            let channel = this.pin(destination, false)?;
            let path = format!("/channels/{channel}/messages/{message_id}");
            let current = match this.request_inner("GET", &path, None, true, true) {
                Ok(value) => value,
                Err(error) if error.is::<MissingStatus>() => return Ok(false),
                Err(error) => return Err(error),
            };
            this.check_message(&current, &channel, Some(message_id))?;
            ensure!(
                status_footer(&current),
                RejectedScope("Discord message is not an owned status card")
            );
            if !status_matches(&current, &desired, &this.guild) {
                let mut payload = desired.clone();
                prepare_edit(&mut payload, &current);
                let receipt = this.request("PATCH", &path, Some(&payload), true)?;
                this.check_message(&receipt, &channel, Some(message_id))?;
                ensure!(
                    status_matches(&receipt, &desired, &this.guild),
                    "Discord status edit receipt does not match"
                );
            }
            if current["pinned"] != true {
                let receipt = this.request(
                    "PUT",
                    &format!("/channels/{channel}/messages/pins/{message_id}"),
                    None,
                    true,
                )?;
                ensure!(receipt.is_null(), "Discord status pin receipt is invalid");
            }
            Ok(true)
        })
    }

    fn platform(&self) -> &str {
        "discord"
    }
    fn account(&self) -> &str {
        &self.account
    }
    fn owner(&self) -> &str {
        &self.owner
    }

    fn poll(
        &mut self,
        offset: Option<i64>,
        destinations: &[Destination],
        history: &[HistoryCursor],
    ) -> Result<Vec<Incoming>> {
        check_stop(&self.stop)?;
        self.expire_memory();
        let offset = offset.unwrap_or(0);
        ensure!(
            (0..i64::MAX).contains(&offset),
            "Invalid Discord local polling offset"
        );
        let root = Destination {
            channel: self.channel.clone(),
            thread: None,
            group: None,
        };
        let mut targets = vec![&root];
        for destination in destinations {
            if self.check_destination(destination).is_ok() && !targets.contains(&destination) {
                targets.push(destination);
            }
        }
        // Dropped/deleted bindings cannot survive in memory as dispatchable work.
        self.pending.retain(|incoming| {
            incoming.sequence >= offset && targets.contains(&&incoming.destination)
        });
        self.files.retain(|id, _| {
            self.pending
                .iter()
                .any(|incoming| file_ids(incoming).any(|file| file == id))
        });
        self.interactions.retain(|id, _| {
            self.pending.iter().any(|incoming| {
                incoming
                    .callback
                    .as_ref()
                    .is_some_and(|callback| callback.id == *id)
            })
        });
        self.next_sequence = self.next_sequence.max(offset);
        if !self.pending.is_empty() {
            return Ok(self.pending.iter().cloned().collect());
        }
        let mut failure = None;
        if let Some(gateway) = &mut self.gateway {
            match gateway.drain(MAX_POLL.saturating_sub(self.raw.len())) {
                Ok(events) => self.raw.extend(events),
                Err(error) => failure = Some(error),
            }
        }
        self.dirty.retain(|channel| {
            targets
                .iter()
                .any(|target| target.thread.as_ref().unwrap_or(&target.channel) == channel)
        });
        // Half the batch is reserved for callbacks; the other half for history.
        // Retrying only readonly validation retains the already-ACKed raw event.
        for _ in 0..self.raw.len().min(MAX_POLL) {
            if self.pending.len() >= MAX_POLL / 2 {
                break;
            }
            let event = self.raw.pop_front().expect("bounded by raw length");
            let channel = event["d"]["channel_id"].as_str().unwrap_or_default();
            let Some(destination) = targets
                .iter()
                .find(|target| target.thread.as_deref().unwrap_or(&target.channel) == channel)
            else {
                continue;
            };
            if event["t"] == "MESSAGE_CREATE" {
                if event["d"]["guild_id"] == self.guild
                    && event["d"]["author"]["id"] == self.owner
                    && event["d"]["author"]["bot"] != true
                    && event["d"].get("webhook_id").is_none()
                {
                    self.mark_dirty(channel);
                }
                continue;
            }
            if event["t"] != "INTERACTION_CREATE" {
                continue;
            }
            match self.decode(&event, destination, false) {
                Ok(Some(incoming)) => self.enqueue(incoming)?,
                Ok(None) => {}
                Err(error) => {
                    self.raw.push_back(event);
                    failure.get_or_insert(error);
                }
            }
        }
        if Instant::now() >= self.next_history || !self.dirty.is_empty() {
            let dirty = self.prefer_dirty.then(|| self.dirty.pop_front()).flatten();
            let target = match dirty.as_deref().and_then(|channel| {
                targets
                    .iter()
                    .find(|target| target.thread.as_deref().unwrap_or(&target.channel) == channel)
            }) {
                Some(target) => *target,
                None => {
                    let target = targets[self.sweep_index % targets.len()];
                    self.sweep_index = (self.sweep_index + 1) % targets.len();
                    target
                }
            };
            self.prefer_dirty = !self.prefer_dirty;
            self.next_history = Instant::now() + HISTORY_INTERVAL;
            let channel = target.thread.as_ref().unwrap_or(&target.channel);
            self.dirty.retain(|id| id != channel);
            if let Err(error) = self.scan_history(target, history, MAX_POLL - self.pending.len()) {
                failure.get_or_insert(error);
            }
        }
        self.files.retain(|id, _| {
            self.pending
                .iter()
                .any(|incoming| file_ids(incoming).any(|file| file == id))
        });
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(self.pending.iter().cloned().collect())
    }

    fn created_cursor(&self, destination: &Destination) -> Option<HistoryCursor> {
        self.check_destination(destination).ok()?;
        let id = destination
            .thread
            .as_deref()
            .filter(|id| snowflake(id) && *id != self.channel && *id != self.category)?;
        Some(HistoryCursor {
            destination: destination.clone(),
            message_id: id.parse().ok()?,
        })
    }

    fn groups_projects(&self) -> bool {
        true
    }

    fn create_group(&mut self, project: &str) -> Result<String> {
        let name = category_name(&crate::project_label(project))?;
        let (category, _) = self.pin_scope()?;
        let created = self.request(
            "POST",
            &format!("/guilds/{}/channels", self.guild),
            Some(&json!({
                "name": name,
                "type": 4,
                "permission_overwrites": category["permission_overwrites"]
            })),
            true,
        )?;
        let id = created["id"]
            .as_str()
            .filter(|id| snowflake(id))
            .ok_or_else(|| anyhow!("Discord project category creation unconfirmed; not retried"))?;
        self.check_group(&created, id)?;
        // Permission overwrites are an unordered set; both lists were validated above.
        let expected = category["permission_overwrites"]
            .as_array()
            .expect("verified category");
        let returned = created["permission_overwrites"]
            .as_array()
            .expect("verified receipt");
        ensure!(
            created["name"] == name
                && returned.len() == expected.len()
                && expected
                    .iter()
                    .all(|overwrite| returned.contains(overwrite)),
            "Discord project category creation unconfirmed; not retried"
        );
        Ok(id.to_owned())
    }

    fn create(&mut self, name: &str, group: Option<&str>) -> Result<Destination> {
        let name = channel_name(name)?;
        let group = group.ok_or(RejectedScope(
            "Discord conversation requires a project category",
        ))?;
        self.check_group_id(group)?;
        self.pin_scope()?;
        let category = self.pin_group(group)?;
        let created = self.request(
            "POST",
            &format!("/guilds/{}/channels", self.guild),
            Some(&json!({
                "name": name,
                "type": 0,
                "parent_id": group,
                "topic": self.ownership_topic,
                "permission_overwrites": category["permission_overwrites"]
            })),
            true,
        )?;
        let id = created["id"]
            .as_str()
            .filter(|id| snowflake(id))
            .ok_or_else(|| anyhow!("Discord channel creation unconfirmed; not retried"))?;
        self.check_conversation(&created, id, group)?;
        ensure!(
            channel_name_matches(&created["name"], &name),
            "Discord channel creation name unconfirmed; not retried"
        );
        Ok(Destination {
            channel: self.channel.clone(),
            thread: Some(id.to_owned()),
            group: Some(group.to_owned()),
        })
    }

    fn rename(&mut self, destination: &Destination, name: &str) -> Result<RenameOutcome> {
        let name = channel_name(name)?;
        let metadata = self.pin_metadata(destination, true)?;
        if channel_name_matches(&metadata["name"], &name) {
            return Ok(RenameOutcome::Applied);
        }
        check_stop(&self.stop)?;
        let channel = destination
            .thread
            .as_deref()
            .expect("conversation was pinned");
        let renamed = match self.request(
            "PATCH",
            &format!("/channels/{channel}"),
            Some(&json!({"name": name})),
            true,
        ) {
            Ok(renamed) => renamed,
            Err(error) => {
                return Ok(match error.downcast_ref::<RateLimited>() {
                    Some(RateLimited(delay)) => RenameOutcome::Deferred(*delay),
                    None => RenameOutcome::Uncertain,
                });
            }
        };
        let confirmed = self
            .check_conversation(
                &renamed,
                channel,
                destination.group.as_deref().expect("pinned group"),
            )
            .is_ok()
            && channel_name_matches(&renamed["name"], &name);
        Ok(if confirmed {
            RenameOutcome::Applied
        } else {
            RenameOutcome::Uncertain
        })
    }

    fn confirm_rename(&mut self, destination: &Destination, name: &str) -> Result<bool> {
        let name = channel_name(name)?;
        let metadata = self.pin_metadata(destination, true)?;
        Ok(channel_name_matches(&metadata["name"], &name))
    }

    fn delete_topic(&mut self, destination: &Destination) -> Result<()> {
        // The router calls this only after exact owner /delete and confirmed agent termination.
        let channel = self.pin(destination, true)?;
        let deleted = self.request("DELETE", &format!("/channels/{channel}"), None, true)?;
        self.check_conversation(
            &deleted,
            &channel,
            destination.group.as_deref().expect("pinned group"),
        )
    }

    fn render(&self, text: &str, format: Format) -> Result<Vec<Rendered>> {
        Ok(rendering::render(text, format))
    }
    fn render_progress(&self, text: &str) -> Result<Rendered> {
        Ok(rendering::render_progress(text))
    }
    fn send(&mut self, destination: &Destination, message: &Rendered) -> Result<()> {
        self.send_tracked(destination, message).map(|_| ())
    }

    fn send_tracked(&mut self, destination: &Destination, message: &Rendered) -> Result<String> {
        let mut payload = self.payload(message, true)?;
        let channel = self.pin(destination, false)?;
        self.quiet(&mut payload, &channel);
        let result = self.request(
            "POST",
            &format!("/channels/{channel}/messages"),
            Some(&payload),
            true,
        )?;
        self.check_message(&result, &channel, None)
    }

    fn edit(
        &mut self,
        destination: &Destination,
        message_id: &str,
        message: &Rendered,
    ) -> Result<()> {
        ensure!(snowflake(message_id), "Invalid Discord message ID");
        let mut payload = self.payload(message, false)?;
        let channel = self.pin(destination, false)?;
        let current = self.pin_message(&channel, message_id)?;
        prepare_edit(&mut payload, &current);
        let result = self.request(
            "PATCH",
            &format!("/channels/{channel}/messages/{message_id}"),
            Some(&payload),
            true,
        )?;
        self.check_message(&result, &channel, Some(message_id))?;
        Ok(())
    }

    fn clear_keyboard(&mut self, destination: &Destination, message_id: &str) -> Result<()> {
        ensure!(snowflake(message_id), "Invalid Discord message ID");
        let channel = self.pin(destination, false)?;
        let current = self.pin_message(&channel, message_id)?;
        let children = components::without_controls(&current)?;
        let payload = json!({"components": children, "allowed_mentions": {"parse": []},
            "flags": current["flags"].as_u64().unwrap_or(0) | 4});
        let result = self.request(
            "PATCH",
            &format!("/channels/{channel}/messages/{message_id}"),
            Some(&payload),
            true,
        )?;
        self.check_message(&result, &channel, Some(message_id))?;
        ensure!(
            !has_any_controls(&result)
                && components::text_content(&result) == components::text_content(&current)
                && components::without_controls(&result)?
                    == components::without_controls(&current)?
                && result["flags"].as_u64().unwrap_or(0) & components::FLAG
                    == current["flags"].as_u64().unwrap_or(0) & components::FLAG,
            "Discord question control cleanup unconfirmed; not retried"
        );
        Ok(())
    }

    fn download(&mut self, photo: &RemotePhoto) -> Result<Image> {
        let (bytes, mime) = self.download_file(&photo.id, &photo.unique_id, photo.size, None)?;
        let image = Image::from_bytes(bytes)?;
        ensure!(
            image.mime() == mime,
            "Discord image bytes do not match verified content type"
        );
        Ok(image)
    }

    fn download_voice(&mut self, voice: &RemoteVoice) -> Result<Audio> {
        ensure!(voice.duration > 0, "Invalid Discord voice duration");
        if voice.size.is_some_and(|size| size > MAX_AUDIO_BYTES as u64) {
            return Err(crate::OversizedVoice(
                "This voice message is over 32 MiB, more than Muxscope transcribes; send it in shorter parts".into(),
            )
            .into());
        }
        let (bytes, _) = self.download_file(
            &voice.id,
            &voice.unique_id,
            voice.size,
            Some(voice.duration),
        )?;
        Audio::from_bytes(bytes)
    }

    fn send_image(
        &mut self,
        destination: &Destination,
        image: &Image,
        caption: Option<&str>,
    ) -> Result<()> {
        ensure!(
            caption.is_none_or(valid_content),
            "Discord image caption exceeds bounds"
        );
        let channel = self.pin(destination, false)?;
        let content = caption.map(|caption| rendering::render(caption, Format::Plain));
        ensure!(
            content.as_ref().is_none_or(|parts| parts.len() <= 1),
            "Discord image caption exceeds rendered bounds"
        );
        let filename = format!("image.{}", image.extension());
        let mut children = Vec::new();
        if let Some(part) = content.as_ref().and_then(|parts| parts.first()) {
            children.extend(
                self.payload(part, false)?["components"]
                    .as_array()
                    .expect("validated caption")
                    .iter()
                    .cloned(),
            );
        }
        children.push(
            json!({"type": 12, "items": [{"media": {"url": format!("attachment://{filename}")}}]}),
        );
        let mut payload = components::message(children).payload;
        payload["attachments"] = json!([{"id": 0, "filename": filename}]);
        self.quiet(&mut payload, &channel);
        let expected_caption = components::text_content(&payload);
        let payload = serde_json::to_string(&payload)?;
        let boundary = format!("muxscope-image-{:016x}", RandomState::new().hash_one(0_u8));
        ensure!(
            !image
                .bytes()
                .windows(boundary.len())
                .any(|part| part == boundary.as_bytes())
                && !payload.contains(&boundary),
            "Discord image multipart delimiter collision"
        );
        let prefix = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: application/json\r\n\r\n{payload}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"files[0]\"; filename=\"image.{}\"\r\nContent-Type: {}\r\n\r\n",
            image.extension(),
            image.mime()
        );
        let suffix = format!("\r\n--{boundary}--\r\n");
        let deadline = Instant::now() + self.timeout();
        let mut retried = None;
        loop {
            check_stop(&self.stop)?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            ensure!(
                !remaining.is_zero(),
                "Discord image upload deadline exceeded"
            );
            let request = self
                .agent
                .post(format!("{}/channels/{channel}/messages", self.endpoint()))
                .header("Authorization", format!("Bot {}", self.token))
                .header(
                    "Content-Type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .header(
                    "Content-Length",
                    (prefix.len() + image.bytes().len() + suffix.len()).to_string(),
                )
                .config()
                .timeout_global(Some(remaining));
            #[cfg(test)]
            let request = if self.endpoint.is_some() {
                request.https_only(false).proxy(None)
            } else {
                request
            };
            // Rebuild only borrowed readers, and only after an explicit confirmed 429.
            let mut body = prefix
                .as_bytes()
                .chain(image.bytes())
                .chain(suffix.as_bytes());
            if let Some(response) = self.response_with_retry(
                request.build().send(ureq::SendBody::from_reader(&mut body)),
                &mut retried,
                deadline,
            )? {
                self.check_message(&response, &channel, None)?;
                let gallery = gallery_attachment(&response, &channel)?.ok_or_else(|| {
                    anyhow!("Discord image attachment receipt unconfirmed; not retried")
                })?;
                ensure!(
                    gallery.filename.is_none_or(|name| name == filename)
                        && gallery.mime.is_none_or(|mime| mime == image.mime())
                        && gallery
                            .size
                            .is_none_or(|size| size == image.bytes().len() as u64)
                        && gallery
                            .url
                            .split('?')
                            .next()
                            .and_then(|url| url.rsplit('/').next())
                            == Some(filename.as_str())
                        && response["flags"].as_u64().unwrap_or(0) & components::FLAG != 0
                        && components::text_content(&response) == expected_caption,
                    "Discord image attachment receipt unconfirmed; not retried"
                );
                return Ok(());
            }
        }
    }

    fn is_private_view(&self, callback_id: &str) -> bool {
        self.interactions
            .get(callback_id)
            .is_some_and(|interaction| {
                interaction.expires > Instant::now()
                    && interaction.destination == self.status_root().expect("Discord root")
                    && self
                        .views
                        .get(&interaction.message_id)
                        .is_some_and(|view| view.expires > Instant::now())
            })
    }

    fn answer_view(&mut self, id: &str, message: &Rendered) -> Result<()> {
        ensure!(snowflake(id), "Invalid Discord callback ID");
        self.expire_memory();
        // A validation failure also consumes this callback; never replay unknown POST outcomes.
        let interaction = self
            .interactions
            .remove(id)
            .ok_or_else(|| anyhow!("Discord callback is expired or already answered"))?;
        ensure!(
            !self.view_feedback.contains_key(id) && self.view_feedback.len() < MAX_CALLBACKS,
            "Discord dashboard interaction is consumed or memory is full"
        );
        // Keep the ID beyond Discord's token lifetime, without retaining its token.
        self.view_feedback
            .insert(id.to_owned(), Instant::now() + Duration::from_secs(15 * 60));
        ensure!(
            interaction.destination == self.status_root().expect("Discord root"),
            RejectedScope("Private dashboard requires the control channel")
        );
        let mut payload = self.status_payload(message)?;
        ensure!(
            status_marker(&payload) == Some(components::VIEW_MARKER),
            "Private dashboard response requires a view panel"
        );
        ensure!(
            self.views.contains_key(&interaction.message_id) || self.views.len() < MAX_CALLBACKS,
            "Discord private view memory is full"
        );
        self.pin(&interaction.destination, false)?;
        let source = self.source_message(&interaction.destination, &interaction.message_id)?;
        let (custom_id, selected) = interaction.view_action.as_ref().ok_or(RejectedScope(
            "Private dashboard requires a read-only dashboard action",
        ))?;
        ensure!(
            has_control(&source, custom_id, selected)
                && canonical_status(&source, &self.guild).is_ok(),
            RejectedScope("Discord dashboard control is no longer current")
        );
        payload["flags"] = json!(components::FLAG | 4 | 64);
        let previous = self.views.remove(&interaction.message_id);
        let (receipt, token, expires) = if let Some(view) = previous {
            // Navigate within the same private panel instead of stacking followup messages.
            // Remove its receipt before PATCH so an uncertain edit cannot authorize later controls.
            prepare_edit(&mut payload, &source);
            let receipt = self.request(
                "PATCH",
                &format!(
                    "/webhooks/{}/{}/messages/{}",
                    self.bot, view.token, interaction.message_id
                ),
                Some(&payload),
                false,
            )?;
            self.check_view(&receipt, Some(&interaction.message_id))?;
            (receipt, view.token, view.expires)
        } else {
            let receipt = self.request(
                "POST",
                &format!("/webhooks/{}/{}", self.bot, interaction.token),
                Some(&payload),
                false,
            )?;
            (receipt, interaction.token, interaction.expires)
        };
        let message_id = self.check_view(&receipt, None)?;
        ensure!(
            status_matches(&receipt, &payload, &self.guild),
            "Discord private view response unconfirmed; not retried"
        );
        self.views.insert(
            message_id,
            PrivateView {
                token,
                expires,
                receipt,
            },
        );
        Ok(())
    }
    fn answer_callback(&mut self, id: &str, text: &str) -> Result<()> {
        ensure!(
            snowflake(id) && !text.is_empty() && valid_content(text),
            "Invalid Discord callback answer"
        );
        self.expire_memory();
        // Consume before any network request: even an uncertain followup is never replayed.
        let interaction = self
            .interactions
            .remove(id)
            .ok_or_else(|| anyhow!("Discord callback is expired or already answered"))?;
        let channel = self.pin(&interaction.destination, false)?;
        self.source_message(&interaction.destination, &interaction.message_id)?;
        let rendered = rendering::render(text, Format::Plain);
        ensure!(
            rendered.len() == 1,
            "Discord callback answer exceeds bounds"
        );
        let mut payload = self.payload(&rendered[0], false)?;
        payload["flags"] = json!(components::FLAG | 4 | 64);
        let result = self.request(
            "POST",
            &format!("/webhooks/{}/{}", self.bot, interaction.token),
            Some(&payload),
            false,
        )?;
        // Interaction followups may carry webhook_id; identity still belongs to this application.
        ensure!(
            result["id"].as_str().is_some_and(snowflake)
                && result["channel_id"] == channel
                && result["author"]["id"] == self.bot
                && result["author"]["bot"] == true
                && result["flags"]
                    .as_u64()
                    .is_some_and(|flags| flags & (64 | components::FLAG) == 64 | components::FLAG),
            "Discord ephemeral callback response unconfirmed; not retried"
        );
        Ok(())
    }

    fn request_reply(&mut self, destination: &Destination, text: &str) -> Result<String> {
        ensure!(!text.is_empty(), "Discord reply prompt is empty");
        let content = format!(
            "{}{text}\nUse Discord's Reply action on this message.",
            super::QUESTION_REPLY_PREFIX
        );
        let parts = rendering::render(&content, Format::Plain);
        ensure!(
            parts.len() == 1,
            "Discord reply prompt exceeds message bounds"
        );
        self.send_tracked(destination, &parts[0])
    }
}

fn check_stop(stop: &AtomicBool) -> Result<()> {
    ensure!(!stop.load(Ordering::Relaxed), "Discord operation stopped");
    Ok(())
}

fn retry_duration(seconds: f64) -> Option<Duration> {
    (seconds.is_finite() && seconds >= 0.0)
        // Unrepresentable hints stay deferred rather than being shortened.
        .then(|| Duration::try_from_secs_f64(seconds).unwrap_or(Duration::MAX))
}

fn snowflake(value: &str) -> bool {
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

fn status_url(value: &str, guild: &str) -> bool {
    let Some(path) = value.strip_prefix("https://discord.com/channels/") else {
        return false;
    };
    let mut parts = path.split('/');
    parts.next() == Some(guild)
        && parts.next().is_some_and(snowflake)
        && parts.next().is_none_or(snowflake)
        && parts.next().is_none()
}

fn status_text(value: &Value, limit: usize) -> Result<String> {
    let text = value
        .as_str()
        // Discord strips surrounding whitespace from visible component text.
        .map(str::trim)
        .ok_or_else(|| anyhow!("Discord status text is missing"))?;
    ensure!(
        !text.is_empty() && !text.contains('\0') && text.encode_utf16().count() <= limit,
        "Discord status text exceeds limits"
    );
    // Links are validated where Markdown is actually rendered, not in literal UI labels.
    Ok(text.to_owned())
}

fn prepare_edit(payload: &mut Value, current: &Value) {
    payload["flags"] = json!(
        current["flags"].as_u64().unwrap_or(0)
            | payload["flags"].as_u64().unwrap_or(0)
            | components::FLAG
    );
    if current["flags"].as_u64().unwrap_or(0) & components::FLAG == 0 {
        payload["content"] = Value::Null;
        payload["embeds"] = json!([]);
        // Muxscope messages have no polls or stickers. Even sticker_ids: []
        // is an unsupported sticker edit and Discord rejects it with code 50080.
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ControlKind {
    None,
    Question,
    Agent,
    Dashboard,
    Inactive,
}

impl ControlKind {
    fn action(self, id: &str) -> bool {
        match self {
            Self::None | Self::Inactive => false,
            // A question menu, or the Retry on a voice failure notice.
            Self::Question => question_callback(id) || retry_callback(id),
            Self::Agent => status_callback(id),
            Self::Dashboard => dashboard_callback(id),
        }
    }
}

fn native_payload(message: &Value, kind: ControlKind, guild: &str) -> Result<Value> {
    ensure!(
        message["flags"].as_u64().unwrap_or(0) & components::FLAG != 0,
        "Discord output must use Components V2"
    );
    let source = message["components"]
        .as_array()
        .ok_or_else(|| anyhow!("Discord components missing"))?;
    ensure!(
        !source.is_empty() && source.len() <= 40,
        "Discord component count exceeds bounds"
    );
    let mut budget = ComponentBudget {
        nodes: 0,
        text: 0,
        ids: Vec::new(),
        kind,
        guild,
    };
    let children = source
        .iter()
        .map(|node| budget.node(node, 0))
        .collect::<Result<Vec<_>>>()?;
    Ok(
        json!({"flags": components::FLAG | 4, "components": children,
        "allowed_mentions": {"parse": []}}),
    )
}

struct ComponentBudget<'a> {
    nodes: usize,
    text: usize,
    ids: Vec<String>,
    kind: ControlKind,
    guild: &'a str,
}

impl ComponentBudget<'_> {
    fn text(&mut self, value: &Value, limit: usize, aggregate: bool) -> Result<String> {
        let raw = value
            .as_str()
            .ok_or_else(|| anyhow!("Missing Discord component text"))?;
        let text = if matches!(
            self.kind,
            ControlKind::Agent | ControlKind::Dashboard | ControlKind::Inactive
        ) {
            status_text(value, limit)?
        } else {
            ensure!(
                !raw.is_empty() && !raw.contains('\0') && raw.encode_utf16().count() <= limit,
                "Discord component text exceeds bounds"
            );
            raw.to_owned()
        };
        if aggregate {
            if matches!(
                self.kind,
                ControlKind::Agent | ControlKind::Dashboard | ControlKind::Inactive
            ) {
                for event in pulldown_cmark::Parser::new(&text) {
                    if let pulldown_cmark::Event::Start(
                        pulldown_cmark::Tag::Link { dest_url, .. }
                        | pulldown_cmark::Tag::Image { dest_url, .. },
                    ) = event
                    {
                        ensure!(
                            status_url(&dest_url, self.guild),
                            "Discord status contains an external link"
                        );
                    }
                }
            }
            self.text += text.encode_utf16().count();
            ensure!(
                self.text <= components::MAX_TEXT_UNITS,
                "Discord aggregate text exceeds bounds"
            );
        }
        Ok(text)
    }

    fn boolean(&self, node: &Value, key: &str, default: bool) -> Result<bool> {
        node.get(key).map_or(Ok(default), |v| {
            v.as_bool()
                .ok_or_else(|| anyhow!("Invalid Discord component boolean"))
        })
    }

    fn id(&mut self, value: &Value) -> Result<String> {
        let id = value
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 100)
            .ok_or_else(|| anyhow!("Invalid Discord component action"))?;
        ensure!(
            !self.ids.iter().any(|seen| seen == id),
            "Duplicate Discord component action"
        );
        self.ids.push(id.to_owned());
        Ok(id.to_owned())
    }

    // Parent types enforce placement, not just tree depth; arbitrary native types are not accepted.
    fn node(&mut self, node: &Value, parent: u64) -> Result<Value> {
        self.nodes += 1;
        ensure!(self.nodes <= 40, "Discord component tree exceeds bounds");
        let typ = node["type"]
            .as_u64()
            .ok_or_else(|| anyhow!("Invalid Discord component type"))?;
        ensure!(
            match parent {
                0 => matches!(typ, 1 | 9 | 10 | 14 | 17),
                17 => matches!(typ, 1 | 9 | 10 | 14),
                9 => matches!(typ, 2 | 10),
                1 => matches!(typ, 2 | 3),
                _ => false,
            },
            "Invalid Discord component placement"
        );
        let mut safe = json!({"type": typ});
        match typ {
            10 => safe["content"] = json!(self.text(&node["content"], 4000, true)?),
            14 => {
                safe["divider"] = json!(self.boolean(node, "divider", true)?);
                let spacing = node.get("spacing").map_or(Some(1), Value::as_u64);
                ensure!(
                    matches!(spacing, Some(1 | 2)),
                    "Invalid Discord separator spacing"
                );
                safe["spacing"] = json!(spacing.unwrap());
            }
            17 | 9 | 1 => {
                let children = node["components"]
                    .as_array()
                    .ok_or_else(|| anyhow!("Missing Discord component children"))?;
                ensure!(
                    !children.is_empty() && children.len() <= 40,
                    "Invalid Discord child count"
                );
                if typ == 1 {
                    ensure!(
                        self.kind != ControlKind::None
                            && ((children.len() <= 5 && children.iter().all(|c| c["type"] == 2))
                                || (children.len() == 1 && children[0]["type"] == 3)),
                        "Invalid Discord control row"
                    );
                } else if typ == 9 {
                    ensure!(
                        children.len() <= 3
                            && children.iter().all(|c| c["type"] == 10)
                            && node["accessory"]["type"] == 2,
                        "Invalid Discord section"
                    );
                    safe["accessory"] = self.node(&node["accessory"], 9)?;
                } else {
                    let color = &node["accent_color"];
                    ensure!(
                        color.is_null() || color.as_u64().is_some_and(|c| c <= 0xffffff),
                        "Invalid Discord accent"
                    );
                    safe["accent_color"] = color.clone();
                    safe["spoiler"] = json!(self.boolean(node, "spoiler", false)?);
                }
                safe["components"] = Value::Array(
                    children
                        .iter()
                        .map(|child| self.node(child, typ))
                        .collect::<Result<Vec<_>>>()?,
                );
            }
            2 => {
                ensure!(self.kind != ControlKind::None, "Unexpected Discord control");
                safe["label"] = json!(self.text(&node["label"], 80, false)?);
                safe["disabled"] = json!(self.boolean(node, "disabled", false)?);
                let style = node["style"].as_u64().unwrap_or(0);
                ensure!((1..=5).contains(&style), "Invalid Discord button style");
                safe["style"] = json!(style);
                if style == 5 {
                    ensure!(
                        matches!(
                            self.kind,
                            ControlKind::Agent | ControlKind::Dashboard | ControlKind::Inactive
                        ) && node.get("custom_id").is_none(),
                        "Unexpected Discord link"
                    );
                    let url = node["url"]
                        .as_str()
                        .filter(|url| url.len() <= 512 && status_url(url, self.guild))
                        .ok_or_else(|| anyhow!("Invalid Discord status link"))?;
                    safe["url"] = json!(url);
                } else {
                    let id = self.id(&node["custom_id"])?;
                    ensure!(
                        self.kind.action(&id) && node.get("url").is_none(),
                        "Unexpected Discord action"
                    );
                    safe["custom_id"] = json!(id);
                }
            }
            3 => {
                let id = self.id(&node["custom_id"])?;
                ensure!(
                    (self.kind == ControlKind::Question && id == rendering::SELECT_ID)
                        || (self.kind == ControlKind::Dashboard
                            && id == presentation::DASHBOARD_SELECT_ID),
                    "Unexpected Discord selector"
                );
                for key in ["min_values", "max_values"] {
                    ensure!(
                        node.get(key).is_none_or(|v| v == 1),
                        "Invalid Discord selector cardinality"
                    );
                    safe[key] = json!(1);
                }
                safe["custom_id"] = json!(id);
                safe["disabled"] = json!(self.boolean(node, "disabled", false)?);
                if let Some(value) = node.get("placeholder") {
                    safe["placeholder"] = json!(self.text(value, 150, false)?);
                }
                let options = node["options"]
                    .as_array()
                    .filter(|o| !o.is_empty() && o.len() <= 25)
                    .ok_or_else(|| anyhow!("Invalid Discord selector options"))?;
                let mut values = Vec::new();
                let mut options_safe = Vec::new();
                let mut defaults = 0;
                for option in options {
                    let value = option["value"]
                        .as_str()
                        .filter(|v| self.kind.action(v))
                        .ok_or_else(|| anyhow!("Invalid Discord selector action"))?;
                    ensure!(!values.contains(&value), "Duplicate Discord selector value");
                    values.push(value);
                    let default = self.boolean(option, "default", false)?;
                    defaults += usize::from(default);
                    let mut item = json!({"label": self.text(&option["label"], 100, false)?,
                        "value": value, "default": default});
                    if let Some(description) = option.get("description") {
                        item["description"] = json!(self.text(description, 100, false)?);
                    }
                    options_safe.push(item);
                }
                ensure!(defaults <= 1, "Invalid Discord selector defaults");
                safe["options"] = json!(options_safe);
            }
            _ => bail!("Unsupported Discord component"),
        }
        Ok(safe)
    }
}

fn status_marker(message: &Value) -> Option<&str> {
    let panels = message["components"].as_array().filter(|p| p.len() == 1)?;
    if panels[0]["type"] != 17 {
        return None;
    }
    let last = panels[0]["components"].as_array()?.last()?;
    if last["type"] != 10 {
        return None;
    }
    let marker = last["content"].as_str()?.trim();
    matches!(
        marker,
        components::AGENT_MARKER
            | components::DASHBOARD_MARKER
            | components::VIEW_MARKER
            | components::INACTIVE_MARKER
    )
    .then_some(marker)
}

fn status_footer(message: &Value) -> bool {
    if message["flags"].as_u64().unwrap_or(0) & components::FLAG != 0 {
        return status_marker(message).is_some();
    }
    // Historical input only: exact saved bot IDs may be upgraded, never created in this form.
    message["embeds"].as_array().is_some_and(|embeds| {
        !embeds.is_empty()
            && embeds.len() <= 10
            && embeds.iter().all(|embed| {
                matches!(
                    embed["footer"]["text"].as_str(),
                    Some("Muxscope agent status" | "Muxscope agent dashboard")
                )
            })
    })
}

fn canonical_status(message: &Value, guild: &str) -> Result<Value> {
    let marker = status_marker(message).ok_or_else(|| anyhow!("Discord status marker missing"))?;
    let kind = if marker == components::AGENT_MARKER {
        ControlKind::Agent
    } else if marker == components::INACTIVE_MARKER {
        ControlKind::Inactive
    } else {
        ControlKind::Dashboard
    };
    native_payload(message, kind, guild)
}

fn status_matches(receipt: &Value, desired: &Value, guild: &str) -> bool {
    receipt["flags"].as_u64().unwrap_or(0) & components::FLAG != 0
        && canonical_status(receipt, guild).is_ok_and(|current| {
            canonical_status(desired, guild).is_ok_and(|desired| current == desired)
        })
}

/// The controls a Discord message may carry and a press may name: what the
/// router sends must be among them, or Discord refuses it.
pub(crate) fn callback_data(value: &str) -> bool {
    status_callback(value)
        || question_callback(value)
        || retry_callback(value)
        || dashboard_callback(value)
}

/// A voice failure notice's Retry: `vr:` and 16 hex digits.
fn retry_callback(value: &str) -> bool {
    value
        .strip_prefix("vr:")
        .is_some_and(|token| token.len() == 16 && token.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn dashboard_callback(value: &str) -> bool {
    presentation::dashboard_action(value).is_some()
}

fn status_callback(value: &str) -> bool {
    let mut parts = value.split(':');
    parts.next() == Some("s")
        && parts
            .next()
            .is_some_and(|token| token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        && matches!(parts.next(), Some("refresh" | "stop"))
        && parts.next().is_none()
}

fn question_callback(value: &str) -> bool {
    value.starts_with("q:")
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-'))
}

fn valid_content(value: &str) -> bool {
    !value.contains('\0') && value.encode_utf16().take(MAX_CONTENT + 1).count() <= MAX_CONTENT
}

fn category_name(project: &str) -> Result<String> {
    ensure!(
        !project.trim().is_empty() && !project.chars().any(char::is_control),
        "Invalid Discord project category name"
    );
    Ok(project.chars().take(100).collect())
}

fn channel_name(value: &str) -> Result<String> {
    ensure!(
        !value.trim().is_empty()
            && value.chars().take(129).count() <= 128
            && !value.chars().any(char::is_control),
        "Invalid Discord channel name"
    );
    // Keep Unicode titles and status glyphs; normalize case and text-channel
    // separators identically for requested, existing, and returned API names.
    let (prefix, value) = value
        .strip_prefix("? ")
        .map_or(("", value), |title| ("❓-", title));
    let mut name = String::with_capacity((prefix.len() + value.len()).min(400));
    name.push_str(prefix);
    let mut count = prefix.chars().count();
    for character in value.chars().flat_map(char::to_lowercase) {
        if character.is_whitespace()
            || (character.is_ascii() && !character.is_alphanumeric() && character != '_')
        {
            if name.is_empty() || name.ends_with('-') {
                continue;
            }
            name.push('-');
        } else {
            name.push(character);
        }
        count += 1;
        if count == 100 {
            break;
        }
    }
    let length = name.trim_end_matches('-').len();
    name.truncate(length);
    if name.is_empty() {
        name.push_str("conversation");
    }
    Ok(name)
}

fn channel_name_matches(value: &Value, expected: &str) -> bool {
    value.as_str().is_some_and(|actual| {
        actual.chars().take(101).count() <= 100
            && (actual == expected || channel_name(actual).is_ok_and(|name| name == expected))
    })
}

fn permission_bits(value: &Value) -> Result<u64> {
    value
        .as_str()
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 20
                && value.bytes().all(|byte| byte.is_ascii_digit())
        })
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| RejectedScope("Discord permission bits are malformed").into())
}

fn question_prompt(value: &str) -> bool {
    value.starts_with(super::QUESTION_PREFIX)
        || value.starts_with(super::QUESTION_REPLY_PREFIX)
        || value.starts_with("Muxscope question\\:\n")
        || value.starts_with("Muxscope question reply\\:\n")
        || value
            .lines()
            .any(|line| line == components::QUESTION_MARKER)
}

fn literal_caption(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut characters = value.chars().peekable();
    while let Some(character) = characters.next() {
        if character == '\\' && characters.peek().is_some_and(char::is_ascii_punctuation) {
            result.push(characters.next().unwrap());
        } else {
            result.push(character);
        }
    }
    result
}

fn file_ids(incoming: &Incoming) -> impl Iterator<Item = &str> {
    [
        incoming.photo.as_ref().map(|photo| photo.id.as_str()),
        incoming.voice.as_ref().map(|voice| voice.id.as_str()),
        incoming
            .reply_photo
            .as_ref()
            .map(|reply| reply.photo.id.as_str()),
        incoming.reply_voice.as_ref().map(|voice| voice.id.as_str()),
    ]
    .into_iter()
    .flatten()
}

fn image_mime(value: &str) -> bool {
    matches!(value, "image/jpeg" | "image/png" | "image/webp")
}
fn audio_mime(value: &str) -> bool {
    matches!(
        value,
        "audio/ogg"
            | "audio/opus"
            | "audio/mpeg"
            | "audio/mp4"
            | "audio/x-m4a"
            | "audio/wav"
            | "audio/x-wav"
    )
}

fn valid_cdn_url(value: &str, channel: &str, attachment: &str) -> bool {
    if value.len() > 4096
        || value
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
        || value.contains(['#', '@', '\\'])
    {
        return false;
    }
    let Ok(uri) = value.parse::<ureq::http::Uri>() else {
        return false;
    };
    uri.scheme_str() == Some("https")
        && uri.port_u16().is_none()
        && matches!(
            uri.host(),
            Some("cdn.discordapp.com" | "media.discordapp.net")
        )
        && uri
            .path()
            .strip_prefix(&format!("/attachments/{channel}/{attachment}/"))
            .is_some_and(|filename| !filename.is_empty() && !filename.contains('/'))
}

fn component_nodes(message: &Value) -> Option<Vec<&Value>> {
    fn walk<'a>(node: &'a Value, parent: u64, out: &mut Vec<&'a Value>) -> Option<()> {
        if out.len() >= 40 {
            return None;
        }
        let typ = node["type"].as_u64()?;
        let allowed = match parent {
            0 => matches!(typ, 1 | 9 | 10 | 12 | 13 | 14 | 17),
            17 => matches!(typ, 1 | 9 | 10 | 12 | 13 | 14),
            9 => typ == 10,
            1 => matches!(typ, 2 | 3),
            99 => matches!(typ, 2 | 11),
            _ => false,
        };
        if !allowed {
            return None;
        }
        out.push(node);
        if matches!(typ, 1 | 9 | 17) {
            let children = node["components"].as_array()?;
            if children.is_empty() || children.len() > 40 {
                return None;
            }
            if typ == 1
                && !((children.len() <= 5 && children.iter().all(|n| n["type"] == 2))
                    || (children.len() == 1 && children[0]["type"] == 3))
            {
                return None;
            }
            if typ == 9 && children.len() > 3 {
                return None;
            }
            for child in children {
                walk(child, typ, out)?;
            }
            if typ == 9 {
                walk(node.get("accessory")?, 99, out)?;
            }
        }
        Some(())
    }
    let mut nodes = Vec::new();
    for node in message["components"].as_array()? {
        walk(node, 0, &mut nodes)?;
    }
    Some(nodes)
}

fn has_control(message: &Value, custom_id: &str, selected: &str) -> bool {
    if status_callback(selected)
        && (custom_id != selected || status_marker(message) != Some(components::AGENT_MARKER))
    {
        return false;
    }
    if dashboard_callback(selected)
        && !matches!(
            status_marker(message),
            Some(components::DASHBOARD_MARKER | components::VIEW_MARKER)
        )
    {
        return false;
    }
    component_nodes(message).is_some_and(|nodes| {
        nodes.iter().any(|node| {
            node.get("disabled").is_none_or(|value| value == false)
                && node["custom_id"] == custom_id
                && ((node["type"] == 2
                    && custom_id == selected
                    && callback_data(selected)
                    && node["style"]
                        .as_u64()
                        .is_some_and(|style| (1..=4).contains(&style))
                    && node.get("url").is_none())
                    || (node["type"] == 3
                        && ["min_values", "max_values"]
                            .iter()
                            .all(|key| node.get(*key).is_none_or(|value| value == 1))
                        && ((custom_id == rendering::SELECT_ID && question_callback(selected))
                            || (custom_id == presentation::DASHBOARD_SELECT_ID
                                && dashboard_callback(selected)))
                        && node["options"].as_array().is_some_and(|options| {
                            options.len() <= 25
                                && options.iter().any(|option| option["value"] == selected)
                        })))
        })
    })
}

fn has_any_controls(message: &Value) -> bool {
    component_nodes(message).is_none_or(|nodes| {
        nodes
            .iter()
            .any(|node| matches!(node["type"].as_u64(), Some(1..=3)))
    })
}

fn question_controls(message: &Value) -> bool {
    component_nodes(message).is_some_and(|nodes| {
        nodes.iter().any(|node| {
            node["custom_id"]
                .as_str()
                .is_some_and(|id| question_callback(id) || id == rendering::SELECT_ID)
        })
    })
}

struct GalleryAttachment<'a> {
    id: &'a str,
    url: &'a str,
    filename: Option<&'a str>,
    mime: Option<&'a str>,
    size: Option<u64>,
}

fn gallery_attachment<'a>(
    message: &'a Value,
    channel: &str,
) -> Result<Option<GalleryAttachment<'a>>> {
    let nodes = component_nodes(message)
        .ok_or_else(|| anyhow!("Discord image components exceed bounds"))?;
    ensure!(
        !nodes
            .iter()
            .any(|node| matches!(node["type"].as_u64(), Some(11 | 13))),
        "Discord image message contains unsupported media"
    );
    let mut galleries = nodes.iter().filter(|node| node["type"] == 12);
    let Some(gallery) = galleries.next() else {
        return Ok(None);
    };
    let items = gallery["items"]
        .as_array()
        .filter(|items| items.len() == 1 && galleries.next().is_none())
        .ok_or_else(|| anyhow!("Discord image message must contain exactly one gallery image"))?;
    let attachments = message["attachments"]
        .as_array()
        .filter(|attachments| attachments.len() <= 1)
        .ok_or_else(|| anyhow!("Discord image attachment metadata is invalid"))?;
    let attachment = attachments.first();
    let media = &items[0]["media"];
    let id = media
        .get("attachment_id")
        .or_else(|| attachment.and_then(|attachment| attachment.get("id")))
        .and_then(Value::as_str)
        .filter(|id| snowflake(id))
        .ok_or_else(|| anyhow!("Discord gallery attachment identity is missing"))?;
    let mut url = media["url"]
        .as_str()
        .ok_or_else(|| anyhow!("Discord gallery attachment URL is missing"))?;
    let upload_name = url
        .strip_prefix("attachment://")
        .filter(|name| !name.is_empty() && !name.contains(['/', '\\', '\0']));
    ensure!(
        upload_name.is_some() || valid_cdn_url(url, channel, id),
        "Discord gallery attachment URL does not match its identity"
    );
    let parse_mime = |value: &'a Value| -> Result<&'a str> {
        value
            .as_str()
            .and_then(|mime| mime.split(';').next())
            .map(str::trim)
            .filter(|mime| image_mime(mime))
            .ok_or_else(|| anyhow!("Discord gallery content type is invalid"))
    };
    let mut mime = media.get("content_type").map(parse_mime).transpose()?;
    let mut filename = None;
    let mut size = None;
    if let Some(attachment) = attachment {
        ensure!(
            attachment["id"] == id && attachment.get("duration_secs").is_none(),
            "Discord gallery has unrelated attachment metadata"
        );
        let name = attachment["filename"]
            .as_str()
            .filter(|name| !name.is_empty() && !name.contains(['/', '\\', '\0']))
            .ok_or_else(|| anyhow!("Discord gallery attachment filename is invalid"))?;
        let resolved = attachment["url"]
            .as_str()
            .filter(|url| valid_cdn_url(url, channel, id))
            .ok_or_else(|| anyhow!("Discord gallery attachment URL is invalid"))?;
        ensure!(
            upload_name.is_none_or(|upload| upload == name),
            "Discord gallery upload does not match its attachment"
        );
        let root_mime = parse_mime(&attachment["content_type"])?;
        ensure!(
            mime.is_none_or(|mime| mime == root_mime),
            "Discord gallery content types disagree"
        );
        size = Some(
            attachment["size"]
                .as_u64()
                .filter(|size| *size > 0 && *size <= MAX_IMAGE_BYTES as u64)
                .ok_or_else(|| anyhow!("Discord gallery attachment size is invalid"))?,
        );
        mime = Some(root_mime);
        filename = Some(name);
        if upload_name.is_some() {
            url = resolved;
        }
    } else if upload_name.is_some()
        && let Some(resolved) = media.get("proxy_url")
    {
        url = resolved
            .as_str()
            .filter(|url| valid_cdn_url(url, channel, id))
            .ok_or_else(|| anyhow!("Discord gallery proxy URL does not match its identity"))?;
    }
    Ok(Some(GalleryAttachment {
        id,
        url,
        filename,
        mime,
        size,
    }))
}

#[cfg(test)]
mod tests;
