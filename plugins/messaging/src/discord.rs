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
mod tests {
    use super::*;
    use base64::Engine;
    use parking_lot::Mutex;
    use std::{
        io::{ErrorKind, Write},
        net::{TcpListener, TcpStream},
        sync::mpsc,
        thread,
    };

    struct Request {
        method: String,
        path: String,
        headers: String,
        body: Vec<u8>,
    }

    impl Request {
        fn json(&self) -> Value {
            serde_json::from_slice(&self.body).unwrap_or(Value::Null)
        }
    }

    struct Reply {
        status: u16,
        body: Vec<u8>,
        mime: &'static str,
        extra_headers: String,
        disconnect: bool,
        delay: Duration,
    }

    impl Reply {
        fn json(value: Value) -> Self {
            Self {
                status: 200,
                body: serde_json::to_vec(&value).unwrap(),
                mime: "application/json",
                extra_headers: String::new(),
                disconnect: false,
                delay: Duration::ZERO,
            }
        }

        fn bytes(bytes: Vec<u8>, mime: &'static str) -> Self {
            Self {
                body: bytes,
                mime,
                ..Self::json(Value::Null)
            }
        }
    }

    struct Server {
        endpoint: String,
        requests: mpsc::Receiver<Request>,
        stop: Arc<AtomicBool>,
        worker: Option<thread::JoinHandle<()>>,
        messages: Arc<Mutex<Vec<Value>>>,
    }

    impl Server {
        fn new(mut handler: impl FnMut(&Request) -> Reply + Send + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
            let (sender, requests) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let stopping = stop.clone();
            let messages = Arc::new(Mutex::new(Vec::new()));
            let stored = messages.clone();
            let worker = thread::spawn(move || {
                while !stopping.load(Ordering::Relaxed) {
                    let (mut stream, _) = match listener.accept() {
                        Ok(connection) => connection,
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                            continue;
                        }
                        Err(_) => break,
                    };
                    // macOS hands on the listener's nonblocking mode.
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    stream
                        .set_write_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let Some(request) = read_request(&mut stream) else {
                        continue;
                    };
                    let mut reply = handler(&request);
                    if reply.status == 404
                        && request.method == "GET"
                        && let Some((route, query)) = request.path.split_once("/messages?")
                    {
                        let channel = route.strip_prefix("/channels/").unwrap();
                        let values = query
                            .split('&')
                            .filter_map(|part| part.split_once('='))
                            .collect::<HashMap<_, _>>();
                        let limit: usize = values["limit"].parse().unwrap();
                        let after = values.get("after").map(|id| id.parse::<u64>().unwrap());
                        let mut page = stored
                            .lock()
                            .iter()
                            .filter(|message: &&Value| {
                                message["channel_id"] == channel
                                    && after.is_none_or(|after| {
                                        message["id"].as_str().unwrap().parse::<u64>().unwrap()
                                            > after
                                    })
                            })
                            .cloned()
                            .collect::<Vec<_>>();
                        page.sort_by_key(|message| {
                            message["id"].as_str().unwrap().parse::<u64>().unwrap()
                        });
                        if after.is_some() {
                            page.truncate(limit);
                            page.reverse();
                        } else {
                            page.reverse();
                            page.truncate(limit);
                        }
                        reply = Reply::json(json!(page));
                    }
                    sender.send(request).unwrap();
                    if reply.disconnect {
                        continue;
                    }
                    let until = Instant::now() + reply.delay;
                    while Instant::now() < until && !stopping.load(Ordering::Relaxed) {
                        thread::sleep(Duration::from_millis(2));
                    }
                    if stopping.load(Ordering::Relaxed) {
                        break;
                    }
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {} Test\r\nContent-Type: {}\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n",
                        reply.status,
                        reply.mime,
                        reply.body.len(),
                        reply.extra_headers
                    );
                    let _ = stream.write_all(&reply.body);
                }
            });
            Self {
                endpoint,
                requests,
                stop,
                worker: Some(worker),
                messages,
            }
        }

        fn connect(&self) -> Discord {
            Discord::connect_for_test(
                &settings(),
                Arc::new(AtomicBool::new(false)),
                &self.endpoint,
                "synthetic.bot.token",
            )
            .unwrap()
        }

        fn push(&self, client: &mut Discord, event: Value) {
            if event["t"] == "MESSAGE_CREATE" {
                let mut message = event["d"].clone();
                if message["guild_id"] == "100" {
                    message.as_object_mut().unwrap().remove("guild_id");
                }
                self.messages.lock().push(message);
            }
            client.push_event_for_test(event);
        }

        fn requests(&self) -> Vec<Request> {
            self.requests.try_iter().collect()
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            self.worker.take().unwrap().join().unwrap();
        }
    }

    fn read_request(stream: &mut TcpStream) -> Option<Request> {
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).ok()?;
            bytes.push(byte[0]);
            if bytes.len() > 16 * 1024 {
                return None;
            }
        }
        let headers = String::from_utf8(bytes).ok()?;
        let mut line = headers.lines().next()?.split_whitespace();
        let method = line.next()?.to_owned();
        let path = line.next()?.to_owned();
        let size = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        if size > MAX_IMAGE_BYTES + 16 * 1024 {
            return None;
        }
        let mut body = vec![0; size];
        stream.read_exact(&mut body).ok()?;
        Some(Request {
            method,
            path,
            headers,
            body,
        })
    }

    fn settings() -> DiscordSettings {
        DiscordSettings {
            owner_id: "42".into(),
            guild_id: "100".into(),
            category_id: "150".into(),
            channel_id: "200".into(),
            token: muxscope_credentials::TokenSource::Env {
                env: "MUXSCOPE_DISCORD_TEST_TOKEN".into(),
            },
        }
    }

    fn overwrites() -> Value {
        json!([
            {"id": "100", "type": 0, "allow": "0", "deny": "1024"},
            {"id": "42", "type": 1, "allow": "1024", "deny": "0"},
            {"id": "123", "type": 1, "allow": "1024", "deny": "0"}
        ])
    }
    fn category() -> Value {
        json!({"id": "150", "guild_id": "100", "type": 4,
            "permission_overwrites": overwrites()})
    }
    fn project_category() -> Value {
        json!({"id": "250", "guild_id": "100", "type": 4, "name": "Project / 日本語",
            "permission_overwrites": overwrites()})
    }
    fn parent() -> Value {
        json!({"id": "200", "guild_id": "100", "type": 0, "parent_id": "150",
            "permission_overwrites": overwrites()})
    }
    fn conversation_metadata() -> Value {
        json!({"id": "300", "guild_id": "100", "parent_id": "250", "type": 0,
            "name": "topic", "topic": "muxscope:channels:123:42:100:150:200",
            "permission_overwrites": overwrites()})
    }
    fn destination() -> Destination {
        Destination {
            channel: "200".into(),
            thread: Some("300".into()),
            group: Some("250".into()),
        }
    }
    fn root() -> Destination {
        Destination {
            channel: "200".into(),
            thread: None,
            group: None,
        }
    }
    fn history() -> Vec<HistoryCursor> {
        vec![
            HistoryCursor {
                destination: root(),
                message_id: 200,
            },
            HistoryCursor {
                destination: destination(),
                message_id: 300,
            },
        ]
    }
    fn message(id: &str, channel: &str, author: &str, content: &str) -> Value {
        json!({"id": id, "channel_id": channel, "type": 0, "edited_timestamp": null,
            "author": {"id": author, "bot": author == "123"}, "content": content, "attachments": [], "components": [], "flags": 0})
    }
    fn dispatch(mut message: Value) -> Value {
        if message.get("guild_id").is_none() {
            message["guild_id"] = json!("100");
        }
        json!({"t": "MESSAGE_CREATE", "s": 900, "d": message})
    }
    fn menu() -> Value {
        let mut message = message("400", "300", "123", "");
        message["flags"] = json!(components::FLAG | 4);
        message["components"] = json!([{"type": 17, "components": [
            {"type": 10, "content": "Choose"},
            {"type": 1, "components": [
                {"type": 2, "style": 2, "custom_id": "q:nonce:0:pick-0:0", "label": "One"}
            ]},
            {"type": 1, "components": [
                {"type": 3, "custom_id": rendering::SELECT_ID, "options": [{"label": "Two", "value": "q:nonce:0:pick-0:1"}]}
            ]},
            {"type": 10, "content": components::QUESTION_MARKER}
        ]}]);
        message
    }
    fn interaction() -> Value {
        json!({"t": "INTERACTION_CREATE", "s": 901, "_muxscope_ack": true, "d": {
            "id": "700", "application_id": "123", "type": 3, "guild_id": "100", "channel_id": "300",
            "member": {"user": {"id": "42", "bot": false}}, "token": "private-interaction-token",
            "message": menu(), "data": {"component_type": 2, "custom_id": "q:nonce:0:pick-0:0"}
        }})
    }
    fn ordinary_reply(request: &Request) -> Reply {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/users/@me") => Reply::json(json!({"id": "123", "bot": true})),
            ("GET", "/channels/150") => Reply::json(category()),
            ("GET", "/channels/250") => Reply::json(project_category()),
            ("GET", "/channels/200") => Reply::json(parent()),
            ("GET", "/channels/300") | ("DELETE", "/channels/300") => {
                Reply::json(conversation_metadata())
            }
            ("POST", "/guilds/100/channels") if request.json()["type"] == 4 => {
                let mut metadata = project_category();
                metadata["name"] = request.json()["name"].clone();
                metadata["permission_overwrites"] = request.json()["permission_overwrites"].clone();
                Reply::json(metadata)
            }
            ("POST", "/guilds/100/channels") | ("PATCH", "/channels/300") => {
                let mut metadata = conversation_metadata();
                if let Some(name) = request.json().get("name") {
                    metadata["name"] = name.clone();
                }
                Reply::json(metadata)
            }
            ("GET", "/channels/300/messages/400") => Reply::json(menu()),
            ("POST", "/channels/300/messages") | ("PATCH", "/channels/300/messages/400") => {
                let mut result = menu();
                let payload = if request.headers.contains("multipart/form-data") {
                    let body = String::from_utf8_lossy(&request.body);
                    let raw = body
                        .split("\r\n\r\n")
                        .nth(1)
                        .unwrap()
                        .split("\r\n--")
                        .next()
                        .unwrap();
                    serde_json::from_str::<Value>(raw).unwrap()
                } else {
                    request.json()
                };
                for key in ["components", "flags"] {
                    if let Some(value) = payload.get(key) {
                        result[key] = value.clone();
                    }
                }
                if request.headers.contains("multipart/form-data") {
                    let gallery = result["components"]
                        .as_array_mut()
                        .unwrap()
                        .iter_mut()
                        .find(|node| node["type"] == 12)
                        .unwrap();
                    gallery["items"][0]["media"] =
                        gallery_message()["components"][1]["items"][0]["media"].clone();
                    // Referenced files belong to the component, not the root attachment list.
                    result["attachments"] = json!([]);
                }
                Reply::json(result)
            }
            ("POST", "/channels/200/messages") => Reply::json(message("400", "200", "123", "sent")),
            ("POST", "/webhooks/123/private-interaction-token") => {
                let mut result = message("800", "300", "123", "accepted");
                result["flags"] = request.json()["flags"].clone();
                result["components"] = request.json()["components"].clone();
                result["webhook_id"] = json!("123");
                Reply::json(result)
            }
            _ => Reply {
                status: 404,
                ..Reply::json(json!({"message": "not found"}))
            },
        }
    }

    #[test]
    fn status_creation_distinguishes_preflight_deferral_and_uncertain_dispatch() {
        for case in ["rate", "disconnect", "server-error"] {
            let server = Server::new(move |request| {
                if request.method == "POST" && request.path == "/channels/300/messages" {
                    return match case {
                        "rate" => Reply {
                            status: 429,
                            extra_headers: "Retry-After: 7200\r\n".into(),
                            ..Reply::json(json!({"retry_after": 3600, "global": false}))
                        },
                        "disconnect" => Reply {
                            disconnect: true,
                            ..Reply::json(Value::Null)
                        },
                        _ => Reply {
                            status: 503,
                            ..Reply::json(Value::Null)
                        },
                    };
                }
                ordinary_reply(request)
            });
            let mut client = server.connect();
            match client
                .create_status(&destination(), &status_rendered())
                .unwrap()
            {
                StatusCreateOutcome::Deferred(delay) => {
                    assert_eq!(case, "rate");
                    assert!(delay >= Duration::from_secs(7200));
                }
                StatusCreateOutcome::Uncertain => assert_ne!(case, "rate"),
                StatusCreateOutcome::Created(_) => panic!("Rejected creation claimed a receipt"),
            }
            assert_eq!(
                server
                    .requests()
                    .iter()
                    .filter(|r| r.method == "POST")
                    .count(),
                1
            );
            // A second invocation while cooling down fails before dispatch.
            assert!(
                client
                    .create_status(&destination(), &status_rendered())
                    .is_err()
            );
            assert!(server.requests().is_empty());
        }
    }

    fn status_rendered() -> Rendered {
        let mut rendered = components::message(vec![components::container(
            vec![
                components::text("## Synthetic session\nRunning"),
                json!({"type": 1, "components": [
                    {"type": 2, "style": 5, "label": "Latest", "url": "https://discord.com/channels/100/300/399"},
                    {"type": 2, "style": 2, "label": "Refresh", "custom_id": "s:0123456789abcdef0123456789abcdef:refresh"}
                ]}),
                components::text(components::AGENT_MARKER),
            ],
            Some(123),
        )]);
        rendered.payload["_muxscope_status"] = json!(true);
        rendered
    }

    fn status_receipt(payload: &Value) -> Value {
        let mut receipt = message("400", "300", "123", "Agent status");
        for key in ["content", "embeds", "components", "flags"] {
            if let Some(value) = payload.get(key) {
                receipt[key] = value.clone();
            }
        }
        receipt["components"][0]["id"] = json!(1);
        receipt["components"][0]["spoiler"] = json!(false);
        receipt["components"][0]["components"][0]["id"] = json!(2);
        receipt["components"][0]["components"][1]["components"][1]["disabled"] = json!(false);
        receipt["pinned"] = json!(true);
        receipt
    }

    #[test]
    fn messages_into_a_muted_agents_channel_suppress_notifications() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        let text = client.render("Done.", Format::Markdown).unwrap().remove(0);
        client.send(&destination(), &text).unwrap();
        client.set_chats(&[super::super::Chat {
            destination: destination(),
            conversation_key: "conversation-a".into(),
            muted: true,
            kept: false,
            deletes_ms: None,
            machine: None,
            declared: None,
            shared: None,
            shared_key: None,
            shares: Vec::new(),
            reload_pending: false,
        }]);
        client.send(&destination(), &text).unwrap();
        let image = Image::from_bytes(png()).unwrap();
        client.send_image(&destination(), &image, None).unwrap();
        client.set_chats(&[]);
        client.set_quiet(true);
        client.send(&destination(), &text).unwrap();
        client.set_quiet(false);
        client.send(&destination(), &text).unwrap();
        let posts: Vec<_> = server
            .requests()
            .into_iter()
            .filter(|request| request.method == "POST" && request.path == "/channels/300/messages")
            .collect();
        assert_eq!(posts.len(), 5);
        assert_ne!(
            posts[3].json()["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
            0
        );
        assert_eq!(
            posts[4].json()["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
            0
        );
        assert_eq!(
            posts[0].json()["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
            0
        );
        assert_ne!(
            posts[1].json()["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
            0
        );
        let body = String::from_utf8_lossy(&posts[2].body);
        let payload: Value = serde_json::from_str(
            body.split("\r\n\r\n")
                .nth(1)
                .unwrap()
                .split("\r\n--")
                .next()
                .unwrap(),
        )
        .unwrap();
        assert_ne!(
            payload["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
            0
        );
    }

    #[test]
    fn status_create_whitelists_native_panels_and_never_pins() {
        let server = Server::new(|request| {
            if request.method == "POST" && request.path == "/channels/300/messages" {
                return Reply::json(status_receipt(&request.json()));
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        let mut rendered = status_rendered();
        rendered.payload["attachments"] = json!([{"id": "foreign"}]);
        rendered.payload["message_reference"] = json!({"message_id": "900"});
        rendered.payload["embeds"] = json!([{"url": "https://evil.example"}]);
        assert!(
            matches!(client.create_status(&destination(), &rendered).unwrap(),
            StatusCreateOutcome::Created(id) if id == "400")
        );
        let requests = server.requests();
        let writes: Vec<_> = requests.iter().filter(|r| r.method != "GET").collect();
        assert_eq!(writes.len(), 1);
        let sent = writes[0].json();
        assert_eq!(sent["flags"], components::FLAG | 4 | 4096);
        assert_eq!(sent["allowed_mentions"], json!({"parse": []}));
        assert!(sent.get("attachments").is_none());
        assert!(sent.get("message_reference").is_none());
        assert!(sent.get("embeds").is_none());
        for (pointer, value) in [
            (
                "/components/0/components/0/content",
                json!("x".repeat(4001)),
            ),
            (
                "/components/0/components/1/components/0/label",
                json!("x".repeat(81)),
            ),
            (
                "/components/0/components/1/components/0/url",
                json!("https://discord.com/channels/999/300"),
            ),
            (
                "/components/0/components/1/components/1/custom_id",
                json!("s:bad:stop"),
            ),
        ] {
            let mut bad = status_rendered();
            *bad.payload.pointer_mut(pointer).unwrap() = value;
            assert!(client.create_status(&destination(), &bad).is_err());
        }
        assert!(server.requests().is_empty());
    }

    #[test]
    fn dashboard_receipt_trimming_does_not_lose_creation_or_repeat_edits() {
        use super::super::presentation::{self, StatusEntry, StatusKind};
        let stored = Arc::new(Mutex::new(None::<Value>));
        let received = stored.clone();
        let server = Server::new(move |request| {
            if request.method == "POST" && request.path == "/channels/200/messages" {
                let payload = request.json();
                let mut receipt = message("400", "200", "123", "");
                receipt["components"] = payload["components"].clone();
                receipt["flags"] = payload["flags"].clone();
                receipt["components"][0]["id"] = json!(42);
                let text = receipt["components"][0]["components"][0]["content"]
                    .as_str()
                    .unwrap()
                    .trim()
                    .to_owned();
                receipt["components"][0]["components"][0]["content"] = json!(text);
                receipt["pinned"] = json!(true);
                *received.lock() = Some(receipt.clone());
                return Reply::json(receipt);
            }
            if request.method == "GET" && request.path == "/channels/200/messages/400" {
                return Reply::json(received.lock().clone().unwrap());
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        let rendered = presentation::dashboard(
            &[StatusEntry {
                project: "project".into(),
                project_id: None,
                detail: None,
                title: "Conversation".into(),
                provider: "omp".into(),
                kind: StatusKind::Ready,
                updated_ms: 0,
                channel_url: "https://discord.com/channels/100/300".into(),
                latest_url: None,
                control_token: None,
                can_stop: false,
            }],
            &presentation::DashboardHealth {
                observed_ms: 0,
                available: true,
            },
        )
        .remove(0);
        assert_eq!(
            client.create_status(&root(), &rendered).unwrap(),
            StatusCreateOutcome::Created("400".into())
        );
        assert!(client.reconcile_status(&root(), "400", &rendered).unwrap());
        let writes: Vec<_> = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].method, "POST");
    }

    #[test]
    fn status_reconcile_updates_once_and_canonical_defaults_do_not_reedit() {
        let mut stored = status_receipt(&status_rendered().payload);
        stored["components"][0]["components"][0]["content"] = json!("Old status");
        stored["pinned"] = json!(false);
        let server =
            Server::new(
                move |request| match (request.method.as_str(), request.path.as_str()) {
                    ("GET", "/channels/300/messages/400") => Reply::json(stored.clone()),
                    ("PATCH", "/channels/300/messages/400") => {
                        stored = status_receipt(&request.json());
                        stored["pinned"] = json!(false);
                        Reply::json(stored.clone())
                    }
                    ("PUT", "/channels/300/messages/pins/400") => {
                        stored["pinned"] = json!(true);
                        Reply {
                            status: 204,
                            ..Reply::json(Value::Null)
                        }
                    }
                    _ => ordinary_reply(request),
                },
            );
        let mut client = server.connect();
        assert!(
            client
                .reconcile_status(&destination(), "400", &status_rendered())
                .unwrap()
        );
        let requests = server.requests();
        assert_eq!(requests.iter().filter(|r| r.method == "PATCH").count(), 1);
        assert_eq!(requests.iter().filter(|r| r.method == "PUT").count(), 1);
        assert!(
            client
                .reconcile_status(&destination(), "400", &status_rendered())
                .unwrap()
        );
        assert!(server.requests().iter().all(|r| r.method == "GET"));
    }

    #[test]
    fn status_uncertain_edit_recovers_by_read_without_replaying_patch() {
        let mut stored = status_receipt(&status_rendered().payload);
        stored["components"][0]["components"][0]["content"] = json!("Old");
        let server =
            Server::new(
                move |request| match (request.method.as_str(), request.path.as_str()) {
                    ("GET", "/channels/300/messages/400") => Reply::json(stored.clone()),
                    ("PATCH", "/channels/300/messages/400") => {
                        stored = status_receipt(&request.json());
                        Reply {
                            disconnect: true,
                            ..Reply::json(Value::Null)
                        }
                    }
                    _ => ordinary_reply(request),
                },
            );
        let mut client = server.connect();
        assert!(
            client
                .reconcile_status(&destination(), "400", &status_rendered())
                .is_err()
        );
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|r| r.method == "PATCH")
                .count(),
            1
        );
        client.status_after.set(None);
        assert!(
            client
                .reconcile_status(&destination(), "400", &status_rendered())
                .unwrap()
        );
        assert!(server.requests().iter().all(|r| r.method == "GET"));
    }

    #[test]
    fn status_creation_rejects_forged_or_divergent_receipts_without_pinning() {
        for case in ["author", "channel", "guild", "content", "hidden", "webhook"] {
            // A checked but divergent receipt is still an uncertain creation.
            let server = Server::new(move |request| {
                if request.method == "POST" && request.path == "/channels/300/messages" {
                    let mut receipt = status_receipt(&request.json());
                    match case {
                        "author" => receipt["author"]["id"] = json!("42"),
                        "channel" => receipt["channel_id"] = json!("301"),
                        "guild" => receipt["guild_id"] = json!("999"),
                        "content" => {
                            receipt["components"][0]["components"][0]["content"] =
                                json!("Other message")
                        }
                        "hidden" => receipt["flags"] = json!(4),
                        "webhook" => receipt["webhook_id"] = json!("123"),
                        _ => unreachable!(),
                    }
                    return Reply::json(receipt);
                }
                ordinary_reply(request)
            });
            let mut client = server.connect();
            assert!(matches!(
                client
                    .create_status(&destination(), &status_rendered())
                    .unwrap(),
                StatusCreateOutcome::Uncertain
            ));
            let requests = server.requests();
            assert_eq!(requests.iter().filter(|r| r.method == "POST").count(), 1);
            assert!(!requests.iter().any(|r| r.method == "PUT"));
        }
    }

    #[test]
    fn status_aggregate_limits_and_dashboard_action_policy_are_enforced() {
        let mut rendered = status_rendered();
        rendered.payload["components"][0]["components"][0]["content"] = json!("x".repeat(3999));
        assert!(canonical_status(&rendered.payload, "100").is_err());
        let mut rendered = status_rendered();
        rendered.payload["components"][0]["components"][2]["content"] =
            json!(components::DASHBOARD_MARKER);
        assert!(canonical_status(&rendered.payload, "100").is_err());
        rendered.payload["components"][0]["components"][1]["components"][1]["custom_id"] =
            json!("d:refresh");
        assert!(canonical_status(&rendered.payload, "100").is_ok());
        rendered.payload["components"][0]["components"][0]["content"] =
            json!("[Session](https://evil.example/)");
        assert!(canonical_status(&rendered.payload, "100").is_err());
    }

    #[test]
    fn status_missing_is_distinct_from_forbidden_and_scope_failures() {
        for code in [403, 404] {
            let server = Server::new(move |request| {
                if request.path == "/channels/300/messages/400" {
                    return Reply {
                        status: code,
                        ..Reply::json(Value::Null)
                    };
                }
                ordinary_reply(request)
            });
            let mut client = server.connect();
            let result = client.reconcile_status(&destination(), "400", &status_rendered());
            if code == 404 {
                assert!(!result.unwrap());
            } else {
                assert!(result.unwrap_err().is::<RejectedScope>());
            }
            assert!(server.requests().iter().all(|r| r.method == "GET"));
        }
        for (path, pointer, replacement) in [
            ("/channels/300/messages/400", "/author/id", json!("42")),
            ("/channels/300/messages/400", "/id", json!("401")),
            ("/channels/300/messages/400", "/guild_id", json!("999")),
            ("/channels/300", "/parent_id", json!("999")),
            ("/channels/300", "/permission_overwrites", json!([])),
            ("/channels/250", "/guild_id", json!("999")),
        ] {
            let server = Server::new(move |request| {
                if request.path == path {
                    let mut value = if path.contains("/messages/") {
                        status_receipt(&status_rendered().payload)
                    } else if path == "/channels/250" {
                        project_category()
                    } else {
                        conversation_metadata()
                    };
                    value[pointer.trim_start_matches('/')] = replacement.clone();
                    if pointer == "/author/id" {
                        value["author"]["id"] = replacement.clone();
                    }
                    return Reply::json(value);
                }
                ordinary_reply(request)
            });
            let mut client = server.connect();
            assert!(
                client
                    .reconcile_status(&destination(), "400", &status_rendered())
                    .unwrap_err()
                    .is::<RejectedScope>()
            );
            assert!(server.requests().iter().all(|r| r.method == "GET"));
        }
    }

    #[test]
    fn exhausted_read_bucket_does_not_starve_status_edits_or_repeat_unchanged_edits() {
        let mut current = message("400", "300", "123", "Historical status");
        current["embeds"] = json!([{"footer": {"text": "Muxscope agent status"}}]);
        current["flags"] = json!(4096);
        current["pinned"] = json!(true);
        let server =
            Server::new(
                move |request| match (request.method.as_str(), request.path.as_str()) {
                    ("GET", "/channels/300/messages/400") => Reply {
                        extra_headers:
                            "X-RateLimit-Remaining: 0\r\nX-RateLimit-Reset-After: 3600\r\n".into(),
                        ..Reply::json(current.clone())
                    },
                    ("PATCH", "/channels/300/messages/400") => {
                        current = status_receipt(&request.json());
                        Reply::json(current.clone())
                    }
                    _ => ordinary_reply(request),
                },
            );
        let mut client = server.connect();
        assert!(
            client
                .reconcile_status(&destination(), "400", &status_rendered())
                .unwrap()
        );
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|request| request.method == "PATCH")
                .count(),
            1
        );
        assert!(
            client
                .reconcile_status(&destination(), "400", &status_rendered())
                .unwrap()
        );
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }

    #[test]
    fn unrepresentable_status_delay_suspends_cosmetics_without_blocking_channel_access() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        server.requests();
        client.defer_status(Duration::MAX);
        assert!(
            client
                .reconcile_status(&destination(), "400", &status_rendered())
                .is_err()
        );
        assert!(server.requests().is_empty());
        assert!(client.pin(&destination(), false).is_ok());
    }

    #[test]
    fn status_long_rate_limits_defer_ticks_without_blocking_core_delivery() {
        let server = Server::new(|request| {
            if request.path == "/channels/300/messages/400" && request.method == "GET" {
                return Reply {
                    status: 429,
                    extra_headers: "Retry-After: 7200\r\n".into(),
                    ..Reply::json(json!({"retry_after": 3600, "global": false}))
                };
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        assert!(
            client
                .reconcile_status(&destination(), "400", &status_rendered())
                .unwrap_err()
                .is::<RateLimited>()
        );
        assert!(
            client
                .status_after
                .get()
                .unwrap()
                .saturating_duration_since(Instant::now())
                > Duration::from_secs(7100)
        );
        server.requests();
        assert!(
            client
                .reconcile_status(&destination(), "400", &status_rendered())
                .is_err()
        );
        assert!(
            client
                .create_status(&destination(), &status_rendered())
                .is_err()
        );
        assert!(server.requests().is_empty());
        assert!(client.pin(&destination(), false).is_ok());
        assert!(!server.requests().is_empty());
    }

    #[test]
    fn status_callbacks_require_current_native_control_and_verified_owner_scope() {
        for case in ["valid", "stale", "nonowner", "spoofed", "guild", "privacy"] {
            let server = Server::new(move |request| {
                if request.path == "/channels/300/messages/400" {
                    let mut current = status_receipt(&status_rendered().payload);
                    if case == "stale" {
                        current["components"] = json!([]);
                    }
                    if case == "spoofed" {
                        current["author"]["id"] = json!("42");
                    }
                    return Reply::json(current);
                }
                if case == "privacy" && request.path == "/channels/300" {
                    let mut metadata = conversation_metadata();
                    metadata["permission_overwrites"] = json!([]);
                    return Reply::json(metadata);
                }
                ordinary_reply(request)
            });
            let mut client = server.connect();
            let mut event = interaction();
            event["d"]["message"] = status_receipt(&status_rendered().payload);
            event["d"]["data"]["custom_id"] = json!("s:0123456789abcdef0123456789abcdef:refresh");
            if case == "nonowner" {
                event["d"]["member"]["user"]["id"] = json!("43");
            }
            if case == "guild" {
                event["d"]["guild_id"] = json!("999");
            }
            let incoming = client.decode(&event, &destination(), false).unwrap();
            assert_eq!(incoming.is_some(), case == "valid");
            if let Some(incoming) = incoming {
                assert!(incoming.text.is_none());
                assert_eq!(
                    incoming.callback.unwrap().data,
                    "s:0123456789abcdef0123456789abcdef:refresh"
                );
            }
            assert!(server.requests().iter().all(|r| r.method == "GET"));
        }
    }

    fn png() -> Vec<u8> {
        base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jf1sAAAAASUVORK5CYII=").unwrap()
    }
    fn wav() -> Vec<u8> {
        let mut bytes = vec![0; 46];
        bytes[..4].copy_from_slice(b"RIFF");
        bytes[4..8].copy_from_slice(&38_u32.to_le_bytes());
        bytes[8..16].copy_from_slice(b"WAVEfmt ");
        bytes[16..20].copy_from_slice(&16_u32.to_le_bytes());
        bytes[20..22].copy_from_slice(&1_u16.to_le_bytes());
        bytes[22..24].copy_from_slice(&1_u16.to_le_bytes());
        bytes[24..28].copy_from_slice(&24_000_u32.to_le_bytes());
        bytes[28..32].copy_from_slice(&48_000_u32.to_le_bytes());
        bytes[32..34].copy_from_slice(&2_u16.to_le_bytes());
        bytes[34..36].copy_from_slice(&16_u16.to_le_bytes());
        bytes[36..40].copy_from_slice(b"data");
        bytes[40..44].copy_from_slice(&2_u32.to_le_bytes());
        bytes
    }
    fn attachment(id: &str, mime: &str, size: usize) -> Value {
        json!({"id": id, "filename": "private-file", "size": size, "content_type": mime,
            "url": format!("https://cdn.discordapp.com/attachments/300/{id}/private-file?ex=abc&is=def&hm=secret")})
    }

    fn gallery_message() -> Value {
        let mut source = message("400", "300", "123", "");
        source["flags"] = json!(components::FLAG);
        source["components"] = json!([
            {"type": 10, "content": "Literal \\*caption\\*"},
            {"type": 12, "items": [{"media": {
                "attachment_id": "501",
                "url": "https://cdn.discordapp.com/attachments/300/501/image.png"
            }}]}
        ]);
        source
    }
    fn reply_to(mut current: Value, reference: Value) -> Value {
        current["type"] = json!(19);
        current["message_reference"] = json!({"type": 0, "message_id": reference["id"], "channel_id": "300", "guild_id": "100"});
        current["referenced_message"] = reference;
        current
    }

    #[test]
    fn transport_routes_exact_mutations_and_never_copies_route_overrides() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        assert_eq!(client.account(), "channels:123:42:100:150:200");
        let target = client.create("topic", Some("250")).unwrap();
        assert_eq!(target, destination());
        client.rename(&target, &"a".repeat(128)).unwrap();
        let mut rendered = client
            .render("**Final** @everyone", Format::Markdown)
            .unwrap()
            .remove(0);
        rendered.payload["channel_id"] = json!("999");
        rendered.payload["message_reference"] = json!({"message_id": "999"});
        rendered.payload["allowed_mentions"] = json!({"parse": ["everyone"]});
        let mut forged = Rendered {
            payload: rendered.payload.clone(),
        };
        forged.payload["components"] = json!([{"type": 2, "url": "https://evil.example"}]);
        assert!(client.send_tracked(&target, &forged).is_err());
        rendered.payload["reply_markup"] =
            json!({"inline_keyboard": [[{"text": "One", "callback_data": "q:nonce:0:pick-0:0"}]]});
        assert_eq!(client.send_tracked(&target, &rendered).unwrap(), "400");
        client
            .edit(
                &target,
                "400",
                &client.render_progress("literal *progress*").unwrap(),
            )
            .unwrap();
        client.clear_keyboard(&target, "400").unwrap();
        assert_eq!(
            client
                .request_reply(&target, "Write another answer")
                .unwrap(),
            "400"
        );
        client
            .send(
                &root(),
                &client.render("root", Format::Plain).unwrap().remove(0),
            )
            .unwrap();
        client
            .send_image(
                &target,
                &Image::from_bytes(png()).unwrap(),
                Some("literal *caption*"),
            )
            .unwrap();
        client.delete_topic(&target).unwrap();
        let requests = server.requests();
        let created = requests
            .iter()
            .find(|request| request.method == "POST" && request.path == "/guilds/100/channels")
            .unwrap()
            .json();
        assert_eq!(
            created,
            json!({
                "name": "topic", "type": 0, "parent_id": "250",
                "topic": "muxscope:channels:123:42:100:150:200",
                "permission_overwrites": overwrites()
            })
        );
        let mutation = requests
            .iter()
            .find(|request| request.method == "POST" && request.path == "/channels/300/messages")
            .unwrap()
            .json();
        assert_eq!(mutation["allowed_mentions"], json!({"parse": []}));
        assert!(mutation.get("channel_id").is_none());
        assert!(mutation.get("message_reference").is_none());
        assert!(has_control(
            &mutation,
            "q:nonce:0:pick-0:0",
            "q:nonce:0:pick-0:0"
        ));
        let renamed = requests
            .iter()
            .find(|request| request.method == "PATCH" && request.path == "/channels/300")
            .unwrap()
            .json();
        assert_eq!(renamed["name"].as_str().unwrap().chars().count(), 100);
        let multipart = requests
            .iter()
            .find(|request| request.headers.contains("multipart/form-data"))
            .unwrap();
        assert!(
            multipart
                .body
                .windows(png().len())
                .any(|part| part == png())
        );
        assert!(String::from_utf8_lossy(&multipart.body).contains("name=\"files[0]\""));
        assert_eq!(requests.last().unwrap().method, "DELETE");
        assert_eq!(requests.last().unwrap().path, "/channels/300");
    }

    #[test]
    fn created_channel_recovers_first_owner_message_before_initial_scan() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        let target = client.create("new conversation", Some("250")).unwrap();
        let saved = [client.created_cursor(&target).unwrap()];
        drop(client);
        let first = message("401", "300", "42", "first owner prompt");
        server.messages.lock().push(first.clone());
        let mut restarted = server.connect();
        restarted.push_event_for_test(dispatch(first));
        let recovered = restarted.poll(None, &[target], &saved).unwrap();
        assert_eq!(recovered[0].text.as_deref(), Some("first owner prompt"));
        assert!(recovered[0].authorized);
    }

    #[test]
    fn history_baselines_current_head_and_waits_for_ack_before_reading_new_input() {
        let server = Server::new(ordinary_reply);
        server.messages.lock().extend([
            message("400", "200", "42", "/new old"),
            message("401", "200", "42", "old prompt"),
        ]);
        let mut client = server.connect();
        let baseline = client.poll(Some(70), &[], &[]).unwrap();
        assert_eq!(baseline.len(), 1);
        assert!(!baseline[0].authorized);
        assert_eq!(
            baseline[0].history,
            Some(HistoryCursor {
                destination: root(),
                message_id: 401
            })
        );
        server
            .messages
            .lock()
            .push(message("402", "200", "42", "/new recovered"));
        let before = server.requests();
        assert!(
            before
                .iter()
                .any(|request| request.path == "/channels/200/messages?limit=1")
        );
        assert_eq!(
            client.poll(Some(70), &[], &[]).unwrap()[0].history,
            baseline[0].history
        );
        assert!(server.requests().is_empty());
        let saved = [baseline[0].history.clone().unwrap()];
        let recovered = client.poll(Some(71), &[], &saved).unwrap();
        assert_eq!(recovered[0].text.as_deref(), Some("/new recovered"));
        assert_eq!(recovered[0].history.as_ref().unwrap().message_id, 402);
        let mut restarted = server.connect();
        let saved = [recovered[0].history.clone().unwrap()];
        assert!(restarted.poll(Some(72), &[], &saved).unwrap().is_empty());
    }

    #[test]
    fn history_empty_root_and_existing_channel_baseline_without_replaying_old_input() {
        let server = Server::new(ordinary_reply);
        server
            .messages
            .lock()
            .push(message("401", "300", "42", "pre-enable prompt"));
        let mut client = server.connect();
        let empty = client.poll(None, &[destination()], &[]).unwrap();
        assert_eq!(empty[0].history.as_ref().unwrap().message_id, 200);
        let mut saved = vec![empty[0].history.clone().unwrap()];
        client.push_event_for_test(dispatch(message("401", "300", "42", "wakeup only")));
        let baseline = client.poll(Some(1), &[destination()], &saved).unwrap();
        assert_eq!(baseline[0].history.as_ref().unwrap().message_id, 401);
        assert!(!baseline[0].authorized);
        saved.push(baseline[0].history.clone().unwrap());
        let mut restarted = server.connect();
        restarted.push_event_for_test(dispatch(message("401", "300", "42", "never gateway input")));
        assert!(
            restarted
                .poll(None, &[destination()], &saved)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn history_pages_past_one_hundred_and_restart_resumes_at_partial_ack() {
        let server = Server::new(ordinary_reply);
        server.messages.lock().extend(
            (401..=525).map(|id| message(&id.to_string(), "200", "42", &format!("prompt {id}"))),
        );
        let mut client = server.connect();
        let saved = [HistoryCursor {
            destination: root(),
            message_id: 400,
        }];
        let first = client.poll(Some(50), &[], &saved).unwrap();
        assert_eq!(
            first
                .iter()
                .map(|item| item.history.as_ref().unwrap().message_id)
                .collect::<Vec<_>>(),
            (401..=416).collect::<Vec<_>>()
        );
        let mut saved = [first[7].history.clone().unwrap()];
        server.requests();
        let remainder = client.poll(Some(58), &[], &saved).unwrap();
        assert_eq!(remainder[0].history.as_ref().unwrap().message_id, 409);
        assert_eq!(remainder[0].sequence, 58);
        assert!(
            server.requests().is_empty(),
            "unacknowledged batch must not refetch"
        );
        drop(client);
        let mut client = server.connect();
        let mut offset = Some(90);
        let mut ids = Vec::new();
        loop {
            let batch = client.poll(offset, &[], &saved).unwrap();
            if batch.is_empty() {
                break;
            }
            for item in &batch {
                assert!(item.authorized);
                ids.push(item.history.as_ref().unwrap().message_id);
            }
            let last = batch.last().unwrap();
            saved[0] = last.history.clone().unwrap();
            offset = Some(last.sequence + 1);
            // Duplicate live deliveries only request another canonical REST scan.
            client.push_event_for_test(dispatch(message("409", "200", "42", "must not dispatch")));
        }
        assert_eq!(ids, (409..=525).collect::<Vec<_>>());
        assert_eq!(saved[0].message_id, 525);
        assert!(
            server
                .requests()
                .iter()
                .filter(|request| request.path.contains("/messages?"))
                .all(|request| request.path.contains("&after="))
        );
    }

    #[test]
    fn history_missing_reference_is_fetched_and_edited_reference_does_not_edit_new_input() {
        let server = Server::new(|request| {
            if request.path == "/channels/300/messages/400" {
                let mut progress = message("400", "300", "123", "Muxscope question\\:\nChoose");
                progress["edited_timestamp"] = json!("2026-09-20T00:00:00Z");
                Reply::json(progress)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let mut current = reply_to(message("401", "300", "42", "new answer"), menu());
        current
            .as_object_mut()
            .unwrap()
            .remove("referenced_message");
        server.push(&mut client, dispatch(current.clone()));
        current["id"] = json!("402");
        current["edited_timestamp"] = json!("2026-09-21T00:00:00Z");
        server.push(&mut client, dispatch(current));
        let incoming = client.poll(None, &[destination()], &history()).unwrap();
        assert_eq!(incoming[0].reply_to.as_deref(), Some("400"));
        assert_eq!(incoming[0].text.as_deref(), Some("new answer"));
        assert!(
            !incoming[1].authorized,
            "edited top-level input remains rejected"
        );
        assert_eq!(incoming[1].history.as_ref().unwrap().message_id, 402);
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|request| request.path == "/channels/300/messages/400")
                .count(),
            1
        );
    }

    #[test]
    fn history_read_outage_and_missing_reference_outage_preserve_unread_cursor() {
        for reference in [false, true] {
            let mut failed = false;
            let server = Server::new(move |request| {
                let failing = if reference {
                    request.path == "/channels/300/messages/400"
                } else {
                    request.path.contains("/channels/300/messages?")
                };
                if failing && !failed {
                    failed = true;
                    Reply {
                        status: 503,
                        ..Reply::json(Value::Null)
                    }
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            let mut current = message("401", "300", "42", "retry readonly recovery");
            if reference {
                current = reply_to(current, menu());
                current
                    .as_object_mut()
                    .unwrap()
                    .remove("referenced_message");
            }
            server.push(&mut client, dispatch(current.clone()));
            assert!(client.poll(None, &[destination()], &history()).is_err());
            assert!(client.pending.is_empty());
            assert!(client.files.is_empty());
            let mut restarted = server.connect();
            restarted.push_event_for_test(dispatch(current));
            let recovered = restarted
                .poll(Some(100), &[destination()], &history())
                .unwrap();
            assert_eq!(
                recovered[0].text.as_deref(),
                Some("retry readonly recovery")
            );
            assert_eq!(recovered[0].history.as_ref().unwrap().message_id, 401);
            assert_eq!(recovered[0].reply_to.as_deref(), reference.then_some("400"));
        }
    }

    #[test]
    fn callback_readonly_pin_failures_retain_raw_event_without_reack_or_mutation_replay() {
        for failed_path in ["/channels/300", "/channels/300/messages/400"] {
            let mut failed = false;
            let server = Server::new(move |request| {
                if request.method == "GET" && request.path == failed_path && !failed {
                    failed = true;
                    Reply {
                        status: 503,
                        ..Reply::json(Value::Null)
                    }
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            client.push_event_for_test(interaction());
            assert!(client.poll(None, &[destination()], &history()).is_err());
            assert_eq!(client.raw.len(), 1);
            let recovered = client.poll(None, &[destination()], &history()).unwrap();
            assert_eq!(recovered[0].callback.as_ref().unwrap().id, "700");
            assert!(recovered[0].history.is_none());
            client.answer_callback("700", "Accepted").unwrap();
            assert!(
                client
                    .poll(
                        Some(recovered[0].sequence + 1),
                        &[destination()],
                        &history()
                    )
                    .unwrap()
                    .is_empty()
            );
            let requests = server.requests();
            assert!(
                !requests
                    .iter()
                    .any(|request| request.path.starts_with("/interactions/"))
            );
            assert_eq!(
                requests
                    .iter()
                    .filter(|request| request.path.starts_with("/webhooks/"))
                    .count(),
                1
            );
        }
    }

    #[test]
    fn history_excludes_deleted_unbound_and_foreign_destinations_without_mutation() {
        let server = Server::new(|request| {
            if request.path == "/channels/301" {
                let mut foreign = conversation_metadata();
                foreign["id"] = json!("301");
                foreign["parent_id"] = json!("999");
                Reply::json(foreign)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        server
            .messages
            .lock()
            .push(message("401", "300", "42", "bound input"));
        client.push_event_for_test(dispatch(message("401", "300", "42", "wake")));
        let recovered = client.poll(None, &[destination()], &history()).unwrap();
        assert_eq!(recovered[0].text.as_deref(), Some("bound input"));
        // Removing a binding discards even the not-yet-acknowledged in-memory input.
        assert!(client.poll(None, &[], &history()).unwrap().is_empty());
        let foreign = Destination {
            channel: "200".into(),
            thread: Some("301".into()),
            group: Some("250".into()),
        };
        let mut restarted = server.connect();
        restarted.push_event_for_test(dispatch(message("401", "301", "42", "foreign")));
        assert!(
            restarted
                .poll(None, &[foreign], &history())
                .unwrap()
                .is_empty()
        );
        let mut restarted = server.connect();
        restarted.push_event_for_test(dispatch(message("401", "302", "42", "deleted")));
        let missing = Destination {
            channel: "200".into(),
            thread: Some("302".into()),
            group: Some("250".into()),
        };
        assert!(
            restarted
                .poll(None, &[missing], &history())
                .unwrap()
                .is_empty()
        );
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }

    #[test]
    fn history_round_robin_and_callbacks_progress_despite_continuously_dirty_root() {
        let server = Server::new(|request| {
            if request.path == "/channels/301" {
                let mut metadata = conversation_metadata();
                metadata["id"] = json!("301");
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let second = Destination {
            channel: "200".into(),
            thread: Some("301".into()),
            group: Some("250".into()),
        };
        let destinations = [destination(), second.clone()];
        let mut saved = history();
        saved.push(HistoryCursor {
            destination: second,
            message_id: 301,
        });
        server
            .messages
            .lock()
            .extend((401..=480).map(|id| message(&id.to_string(), "200", "42", "busy root")));
        server.messages.lock().extend([
            message("501", "300", "42", "quiet channel"),
            message("502", "301", "42", "another quiet channel"),
        ]);
        let mut client = server.connect();
        let mut offset = None;
        let mut seen = Vec::new();
        for iteration in 0..8 {
            client.push_event_for_test(dispatch(message("480", "200", "42", "hint")));
            if iteration == 2 {
                client.push_event_for_test(interaction());
            }
            let batch = client.poll(offset, &destinations, &saved).unwrap();
            for item in &batch {
                if let Some(cursor) = &item.history {
                    saved
                        .iter_mut()
                        .find(|stored| stored.destination == cursor.destination)
                        .unwrap()
                        .message_id = cursor.message_id;
                }
                if let Some(text) = &item.text {
                    seen.push(text.clone());
                }
                if item.callback.is_some() {
                    seen.push("callback".into());
                }
                offset = Some(item.sequence + 1);
            }
        }
        assert!(seen.iter().any(|text| text == "quiet channel"));
        assert!(seen.iter().any(|text| text == "another quiet channel"));
        assert!(seen.iter().any(|text| text == "callback"));
    }

    #[test]
    fn partial_history_read_failure_cannot_acknowledge_past_the_undelivered_reply() {
        let mut failed = false;
        let server = Server::new(move |request| {
            if request.path == "/channels/300/messages/400" && !failed {
                failed = true;
                Reply {
                    status: 503,
                    ..Reply::json(Value::Null)
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        server.push(&mut client, dispatch(message("401", "300", "42", "first")));
        let mut reply = reply_to(message("402", "300", "42", "second"), menu());
        reply.as_object_mut().unwrap().remove("referenced_message");
        server.push(&mut client, dispatch(reply));
        assert!(client.poll(Some(20), &[destination()], &history()).is_err());
        let held = client.poll(Some(20), &[destination()], &history()).unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].history.as_ref().unwrap().message_id, 401);
        let mut saved = history();
        saved[1] = held[0].history.clone().unwrap();
        client.push_event_for_test(dispatch(message("402", "300", "42", "hint")));
        // The round-robin turn may visit root first; the hint remains queued.
        let mut recovered = client.poll(Some(21), &[destination()], &saved).unwrap();
        if recovered.is_empty() {
            recovered = client.poll(Some(21), &[destination()], &saved).unwrap();
        }
        assert_eq!(recovered[0].text.as_deref(), Some("second"));
        assert_eq!(recovered[0].history.as_ref().unwrap().message_id, 402);
        assert_eq!(recovered[0].reply_to.as_deref(), Some("400"));
    }

    #[test]
    fn missing_history_permission_baselines_metadata_head_and_existing_cursor_never_jumps() {
        let visible = Arc::new(AtomicBool::new(false));
        let readable = visible.clone();
        let server = Server::new(move |request| {
            if request.path == "/channels/200" {
                let mut metadata = parent();
                metadata["last_message_id"] = json!("450");
                Reply::json(metadata)
            } else if request.path.contains("/messages?") && !readable.load(Ordering::Relaxed) {
                Reply::json(json!([]))
            } else {
                ordinary_reply(request)
            }
        });
        server.messages.lock().extend([
            message("440", "200", "42", "old pre-enable prompt"),
            message("450", "200", "42", "old latest prompt"),
        ]);
        let mut client = server.connect();
        let baseline = client.poll(None, &[], &[]).unwrap();
        assert_eq!(baseline[0].history.as_ref().unwrap().message_id, 450);
        assert!(!baseline[0].authorized);
        let mut established = server.connect();
        let old_cursor = [HistoryCursor {
            destination: root(),
            message_id: 430,
        }];
        assert!(established.poll(None, &[], &old_cursor).unwrap().is_empty());
        visible.store(true, Ordering::Relaxed);
        server
            .messages
            .lock()
            .push(message("451", "200", "42", "new prompt"));
        let recovered = client
            .poll(Some(1), &[], &[baseline[0].history.clone().unwrap()])
            .unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].text.as_deref(), Some("new prompt"));
        // Existing pre-outage cursors still recover unread old messages.
        established.push_event_for_test(dispatch(message("451", "200", "42", "hint")));
        let recovered = established.poll(None, &[], &old_cursor).unwrap();
        assert_eq!(
            recovered
                .iter()
                .map(|item| item.history.as_ref().unwrap().message_id)
                .collect::<Vec<_>>(),
            vec![440, 450, 451]
        );
    }

    #[test]
    fn malformed_metadata_history_head_does_not_create_a_guessed_baseline() {
        let server = Server::new(|request| {
            if request.path == "/channels/200" {
                let mut metadata = parent();
                metadata["last_message_id"] = json!("0450");
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(client.poll(None, &[], &[]).is_err());
        assert!(client.pending.is_empty());
    }

    #[test]
    fn poll_assigns_local_offsets_and_preserves_pending_and_overflow() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        for index in 0..20 {
            server.push(
                &mut client,
                dispatch(message(
                    &(400 + index).to_string(),
                    "200",
                    "42",
                    &index.to_string(),
                )),
            );
        }
        let first = client.poll(Some(17), &[destination()], &history()).unwrap();
        assert_eq!(
            first.iter().map(|item| item.sequence).collect::<Vec<_>>(),
            (17..33).collect::<Vec<_>>()
        );
        assert_eq!(
            client.poll(Some(17), &[destination()], &history()).unwrap()[0]
                .text
                .as_deref(),
            Some("0")
        );
        let mut saved = history();
        saved[0].message_id = 415;
        let next = client.poll(Some(33), &[destination()], &saved).unwrap();
        assert_eq!(
            next.iter().map(|item| item.sequence).collect::<Vec<_>>(),
            vec![33, 34, 35, 36]
        );
        assert_eq!(next[0].text.as_deref(), Some("16"));
        saved[0].message_id = 419;
        assert!(
            client
                .poll(Some(37), &[destination()], &saved)
                .unwrap()
                .is_empty()
        );
        assert!(client.poll(Some(-1), &[destination()], &saved).is_err());
    }

    #[test]
    fn incoming_rejects_other_owner_guild_webhook_dm_and_foreign_channels() {
        let server = Server::new(|request| {
            if request.path == "/channels/301" {
                let mut metadata = conversation_metadata();
                metadata["id"] = json!("301");
                metadata["parent_id"] = json!("999");
                Reply::json(metadata)
            } else if request.path == "/channels/302" {
                let mut metadata = conversation_metadata();
                metadata["id"] = json!("302");
                metadata["topic"] = json!("muxscope:channels:999:42:100:150:200");
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let base = message("401", "300", "42", "owned");
        let mut wrong_guild = base.clone();
        wrong_guild["guild_id"] = json!("101");
        let mut dm = base.clone();
        dm["channel_id"] = Value::Null;
        let mut webhook = base.clone();
        webhook["webhook_id"] = json!("42");
        for (index, mut event) in [
            message("401", "300", "43", "outsider"),
            message("401", "300", "123", "bot"),
            message("401", "301", "42", "foreign-parent"),
            message("401", "302", "42", "foreign-owner"),
            message("401", "0300", "42", "noncanonical"),
            wrong_guild,
            dm,
            webhook,
            base,
        ]
        .into_iter()
        .enumerate()
        {
            event["id"] = json!((401 + index).to_string());
            server.push(&mut client, dispatch(event));
        }
        let incoming = client
            .poll(None, &[destination()], &history())
            .unwrap()
            .into_iter()
            .filter(|item| item.authorized)
            .collect::<Vec<_>>();
        assert_eq!(incoming.len(), 1);
        assert_eq!(incoming[0].text.as_deref(), Some("owned"));
        assert_eq!(incoming[0].destination, destination());
    }

    #[test]
    fn metadata_revalidation_prevents_moved_channel_and_wrong_receipt_mutations() {
        let server = Server::new(|request| {
            if request.path == "/channels/300" {
                let mut metadata = conversation_metadata();
                metadata["guild_id"] = json!("101");
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let rendered = client.render("private", Format::Plain).unwrap().remove(0);
        assert!(client.send(&destination(), &rendered).is_err());
        assert!(client.delete_topic(&destination()).is_err());
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );

        let server = Server::new(|request| {
            if request.path == "/channels/300/messages/400" {
                Reply::json(message("400", "300", "42", "not bot-owned"))
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(client.edit(&destination(), "400", &rendered).is_err());
        assert!(client.clear_keyboard(&destination(), "400").is_err());
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }

    #[test]
    fn conversation_send_never_performs_implicit_channel_mutations() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        client
            .send(
                &destination(),
                &client.render("input", Format::Plain).unwrap().remove(0),
            )
            .unwrap();
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations.len(), 1);
        assert_eq!(mutations[0].method, "POST");
        assert_eq!(mutations[0].path, "/channels/300/messages");
    }

    #[test]
    fn referenced_images_and_owner_voice_remain_exact_and_download_without_credentials() {
        let server = Server::new(|request| match request.path.as_str() {
            "/cdn/300/501" | "/cdn/300/502" => Reply::bytes(png(), "image/png"),
            "/cdn/300/503" => Reply::bytes(wav(), "audio/wav"),
            _ => ordinary_reply(request),
        });
        let mut client = server.connect();
        let mut reference = message("401", "300", "123", "original caption");
        reference["attachments"] = json!([attachment("501", "image/png", png().len())]);
        let mut current = message("402", "300", "42", "current caption");
        current["attachments"] = json!([attachment("502", "image/png", png().len())]);
        server.push(&mut client, dispatch(reply_to(current, reference)));
        let mut reference = message("403", "300", "42", "");
        reference["flags"] = json!(8192);
        let mut audio = attachment("503", "audio/wav", wav().len());
        audio["duration_secs"] = json!(0.5);
        reference["attachments"] = json!([audio]);
        server.push(
            &mut client,
            dispatch(reply_to(
                message("404", "300", "42", "about this"),
                reference.clone(),
            )),
        );
        reference["id"] = json!("405");
        server.push(&mut client, dispatch(reference));
        let incoming = client.poll(None, &[destination()], &history()).unwrap();
        assert_eq!(incoming.len(), 3);
        let first = &incoming[0];
        assert_eq!(first.text.as_deref(), Some("current caption"));
        let replied = first.reply_photo.as_ref().unwrap();
        assert_eq!(replied.caption.as_deref(), Some("original caption"));
        assert_eq!(client.download(&replied.photo).unwrap().bytes(), png());
        assert_eq!(
            client
                .download(first.photo.as_ref().unwrap())
                .unwrap()
                .bytes(),
            png()
        );
        client
            .download_voice(incoming[1].reply_voice.as_ref().unwrap())
            .unwrap();
        assert!(incoming[2].text.is_none());
        client
            .download_voice(incoming[2].voice.as_ref().unwrap())
            .unwrap();
        assert!(!replied.photo.id.contains("https"));
        assert_eq!(replied.photo.unique_id, "300:501");
        let downloads = server
            .requests()
            .into_iter()
            .filter(|request| request.path.starts_with("/cdn/"))
            .collect::<Vec<_>>();
        assert_eq!(downloads.len(), 4);
        assert!(downloads.iter().all(|request| {
            !request
                .headers
                .to_ascii_lowercase()
                .contains("authorization:")
        }));
    }

    #[test]
    fn text_replies_carry_the_owners_or_this_bots_replied_to_text() {
        const ORIGINAL: &str = "Opening a chat isn't as snappy as I'd like it to be";
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        let owner = message("401", "300", "42", ORIGINAL);
        let current = message("402", "300", "42", "Did you see this?");
        server.push(&mut client, dispatch(reply_to(current, owner)));
        let bot = message("403", "300", "123", "Fixed \\*it\\* in `chat.rs`");
        let current = message("404", "300", "42", "Since when?");
        server.push(&mut client, dispatch(reply_to(current, bot)));
        let current = message("405", "300", "42", "my answer");
        server.push(&mut client, dispatch(reply_to(current, menu())));
        let incoming = client.poll(None, &[destination()], &history()).unwrap();
        assert_eq!(incoming.len(), 3);
        assert!(incoming.iter().all(|item| item.authorized));
        let quoted = |index: usize| {
            incoming[index]
                .reply_text
                .as_ref()
                .map(|reply| (reply.text.as_str(), reply.owner))
        };
        assert_eq!(quoted(0), Some((ORIGINAL, true)));
        assert_eq!(incoming[0].text.as_deref(), Some("Did you see this?"));
        assert_eq!(quoted(1), Some(("Fixed *it* in `chat.rs`", false)));
        // A question menu still takes the reply as its answer, never as a quote.
        assert_eq!(incoming[2].reply_to.as_deref(), Some("400"));
        assert!(incoming[2].reply_text.is_none());
    }

    #[test]
    fn unsupported_or_unavailable_references_never_become_contextless_input() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        let mut reference = message("401", "300", "123", "caption");
        reference["attachments"] = json!([attachment("501", "image/png", png().len())]);
        let base = reply_to(message("402", "300", "42", "do this"), reference);
        let mut cases = Vec::new();
        for key in ["id", "channel_id", "guild_id"] {
            let mut changed = base.clone();
            changed["referenced_message"][key] = json!("999");
            cases.push(changed);
        }
        for key in ["message_id", "channel_id", "guild_id"] {
            let mut changed = base.clone();
            changed["message_reference"][key] = json!("999");
            cases.push(changed);
        }
        let mut deleted = base.clone();
        deleted["referenced_message"] = Value::Null;
        cases.push(deleted);
        let mut missing = base.clone();
        missing
            .as_object_mut()
            .unwrap()
            .remove("referenced_message");
        cases.push(missing);
        let mut forward = base.clone();
        forward["message_reference"]["type"] = json!(1);
        cases.push(forward);
        let mut snapshot = base.clone();
        snapshot["message_snapshots"] = json!([]);
        cases.push(snapshot);
        let mut webhook = base.clone();
        webhook["referenced_message"]["webhook_id"] = json!("123");
        cases.push(webhook);
        let mut unsupported = base.clone();
        unsupported["referenced_message"]["attachments"][0]["content_type"] =
            json!("application/pdf");
        cases.push(unsupported);
        let mut multiple = base.clone();
        multiple["referenced_message"]["attachments"]
            .as_array_mut()
            .unwrap()
            .push(attachment("502", "image/png", png().len()));
        cases.push(multiple);
        let mut missing_content = base.clone();
        missing_content["referenced_message"]
            .as_object_mut()
            .unwrap()
            .remove("content");
        cases.push(missing_content);
        for (index, mut case) in cases.into_iter().enumerate() {
            case["id"] = json!((402 + index).to_string());
            server.push(&mut client, dispatch(case));
        }
        assert!(
            client
                .poll(None, &[destination()], &history())
                .unwrap()
                .iter()
                .all(|item| !item.authorized)
        );
    }

    #[test]
    fn invalid_attachments_urls_durations_and_sizes_fail_closed() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        let base = attachment("501", "image/png", png().len());
        let bad_urls = [
            "http://cdn.discordapp.com/attachments/300/501/file",
            "https://cdn.discordapp.com.evil.example/attachments/300/501/file",
            "https://cdn.discordapp.com@evil.example/attachments/300/501/file",
            "https://cdn.discordapp.com:443/attachments/300/501/file",
            "https://cdn.discordapp.com/attachments/999/501/file",
            "https://cdn.discordapp.com/attachments/300/999/file",
            "https://cdn.discordapp.com/attachments/300/501/file#fragment",
        ];
        for (index, url) in bad_urls.into_iter().enumerate() {
            let mut file = base.clone();
            file["url"] = json!(url);
            let mut current = message(&(402 + index).to_string(), "300", "42", "not contextless");
            current["attachments"] = json!([file]);
            server.push(&mut client, dispatch(current));
        }
        let mut oversized = base.clone();
        oversized["size"] = json!(MAX_IMAGE_BYTES + 1);
        let mut current = message("450", "300", "42", "not contextless");
        current["attachments"] = json!([oversized]);
        server.push(&mut client, dispatch(current));
        let mut voice = message("451", "300", "42", "");
        voice["flags"] = json!(8192);
        let mut file = attachment("501", "audio/ogg", 100);
        file["duration_secs"] = json!(0);
        voice["attachments"] = json!([file]);
        server.push(&mut client, dispatch(voice));
        assert!(
            client
                .poll(None, &[destination()], &history())
                .unwrap()
                .iter()
                .all(|item| !item.authorized)
        );
        assert!(client.files.is_empty());
    }

    #[test]
    fn download_enforces_size_type_redirect_deadline_and_memory_identity() {
        for failure in ["size", "mime", "redirect", "deadline"] {
            let server = Server::new(move |request| {
                if request.path.starts_with("/cdn/") {
                    match failure {
                        "size" => Reply::bytes(vec![0; png().len() + 1], "image/png"),
                        "mime" => Reply::bytes(png(), "text/html"),
                        "redirect" => Reply {
                            status: 302,
                            extra_headers: "Location: https://evil.example/private\r\n".into(),
                            ..Reply::bytes(png(), "image/png")
                        },
                        _ => Reply {
                            delay: Duration::from_secs(2),
                            ..Reply::bytes(png(), "image/png")
                        },
                    }
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            let mut current = message("401", "300", "42", "");
            current["attachments"] = json!([attachment("501", "image/png", png().len())]);
            server.push(&mut client, dispatch(current));
            let incoming = client.poll(None, &[destination()], &history()).unwrap();
            let photo = incoming[0].photo.as_ref().unwrap();
            client.request_timeout = Duration::from_millis(500);
            assert!(client.download(photo).is_err());
            let mut wrong = photo.clone();
            wrong.unique_id = "300:999".into();
            assert!(client.download(&wrong).is_err());
            let requests = server.requests();
            assert_eq!(
                requests
                    .iter()
                    .filter(|request| request.path.starts_with("/cdn/"))
                    .count(),
                1
            );
        }
    }

    #[test]
    fn question_callbacks_require_ack_owner_exact_bot_source_and_live_control() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        let mut no_ack = interaction();
        no_ack["_muxscope_ack"] = json!(false);
        let mut wrong_owner = interaction();
        wrong_owner["d"]["member"]["user"]["id"] = json!("43");
        let mut webhook = interaction();
        webhook["d"]["message"]["webhook_id"] = json!("123");
        let mut stale = interaction();
        stale["d"]["data"]["custom_id"] = json!("q:nonce:0:pick-0:9");
        let mut wrong_message = interaction();
        wrong_message["d"]["message"]["author"]["id"] = json!("42");
        for event in [no_ack, wrong_owner, webhook, stale, wrong_message] {
            server.push(&mut client, event);
        }
        assert!(
            client
                .poll(None, &[destination()], &history())
                .unwrap()
                .is_empty()
        );
        let mut selected = interaction();
        selected["d"]["data"] = json!({"component_type": 3, "custom_id": rendering::SELECT_ID, "values": ["q:nonce:0:pick-0:1"]});
        server.push(&mut client, selected);
        let incoming = client.poll(None, &[destination()], &history()).unwrap();
        assert_eq!(
            incoming[0].callback.as_ref().unwrap().data,
            "q:nonce:0:pick-0:1"
        );
        client.answer_callback("700", "Accepted").unwrap();
        assert!(client.answer_callback("700", "duplicate").is_err());
        client.clear_keyboard(&destination(), "400").unwrap();
        let requests = server.requests();
        let followup = requests
            .iter()
            .find(|request| request.path.starts_with("/webhooks/"))
            .unwrap();
        assert_eq!(followup.json()["flags"], components::FLAG | 68);
        assert_eq!(followup.json()["allowed_mentions"], json!({"parse": []}));
        assert!(
            !followup
                .headers
                .to_ascii_lowercase()
                .contains("authorization:")
        );
        assert!(
            requests
                .iter()
                .all(|request| !request.path.starts_with("/interactions/"))
        );
        let cleaned = requests.last().unwrap().json();
        assert!(!has_any_controls(&cleaned));
        assert_eq!(
            components::text_content(&cleaned),
            components::text_content(&menu())
        );
    }

    /// Review (voice): the router's voice-failure notice carries a `vr:` Retry
    /// button. Discord must send it and deliver its press, or the notice is
    /// never sent, its intent stays uncertain, and the press is dropped.
    #[test]
    fn review_voice_retry_button_is_sent_and_its_press_delivered() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        let target = client.create("topic", Some("250")).unwrap();
        let mut rendered = client
            .render(
                "Transcribing your voice note failed. Retry fetches and transcribes it again, within the hour.",
                Format::Plain,
            )
            .unwrap()
            .remove(0);
        rendered.payload["reply_markup"] = json!({"inline_keyboard": [[{"text": "Retry", "callback_data": "vr:0123456789abcdef"}]]});
        let sent = client.send_tracked(&target, &rendered);
        assert!(sent.is_ok(), "{:#}", sent.unwrap_err());
        assert!(
            callback_data("vr:0123456789abcdef"),
            "a Retry press is dropped"
        );
    }

    /// Review (voice, second pass): a press on the Retry Discord was sent is
    /// delivered by the transport itself, through the source-message check
    /// against the message as Discord stored it.
    #[test]
    fn review_a_press_on_the_sent_voice_retry_reaches_the_router() {
        let stored = Arc::new(Mutex::new(None::<Value>));
        let keep = stored.clone();
        let server = Server::new(move |request: &Request| {
            match (request.method.as_str(), request.path.as_str()) {
                ("POST", "/channels/300/messages") => {
                    let mut result = message("400", "300", "123", "");
                    for key in ["components", "flags"] {
                        if let Some(value) = request.json().get(key) {
                            result[key] = value.clone();
                        }
                    }
                    *keep.lock() = Some(result.clone());
                    Reply::json(result)
                }
                ("GET", "/channels/300/messages/400") => Reply::json(keep.lock().clone().unwrap()),
                _ => ordinary_reply(request),
            }
        });
        let mut client = server.connect();
        let target = client.create("topic", Some("250")).unwrap();
        let mut rendered = client
            .render(
                "Transcribing your voice note failed. Retry fetches and transcribes it again, within the hour.",
                Format::Plain,
            )
            .unwrap()
            .remove(0);
        rendered.payload["reply_markup"] = json!({"inline_keyboard": [[{"text": "Retry", "callback_data": "vr:0123456789abcdef"}]]});
        assert_eq!(client.send_tracked(&target, &rendered).unwrap(), "400");
        let mut press = interaction();
        press["d"]["message"] = stored.lock().clone().unwrap();
        press["d"]["data"] = json!({"component_type": 2, "custom_id": "vr:0123456789abcdef"});
        server.push(&mut client, press);
        let incoming = client.poll(None, &[destination()], &history()).unwrap();
        assert_eq!(incoming.len(), 1, "the press was dropped");
        let callback = incoming[0].callback.as_ref().unwrap();
        assert_eq!(
            (callback.data.as_str(), callback.message_id.as_str()),
            ("vr:0123456789abcdef", "400")
        );
    }

    #[test]
    fn escaped_custom_question_prompt_retains_reply_identity() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        let rendered = client
            .render("Which option?", Format::Question)
            .unwrap()
            .remove(0);
        let mut question = message("400", "300", "123", "");
        question["components"] = rendered.payload["components"].clone();
        question["flags"] = rendered.payload["flags"].clone();
        server.push(
            &mut client,
            dispatch(reply_to(message("401", "300", "42", "my answer"), question)),
        );
        let incoming = client.poll(None, &[destination()], &history()).unwrap();
        assert_eq!(incoming[0].reply_to.as_deref(), Some("400"));
        assert_eq!(incoming[0].text.as_deref(), Some("my answer"));
    }

    #[test]
    fn uncertain_mutations_are_not_retried_and_callbacks_are_consumed() {
        for failure in ["disconnect", "invalid", "rate-limit"] {
            let server = Server::new(move |request| {
                if request.method == "POST"
                    && (request.path.contains("/messages") || request.path.contains("/webhooks/"))
                {
                    match failure {
                        "disconnect" => Reply {
                            disconnect: true,
                            ..Reply::json(Value::Null)
                        },
                        "invalid" => {
                            Reply::bytes(b"invalid secret response".to_vec(), "application/json")
                        }
                        _ => Reply {
                            status: 429,
                            ..Reply::json(json!({"retry_after": 0}))
                        },
                    }
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            let rendered = client.render("once", Format::Plain).unwrap().remove(0);
            let error = client
                .send(&destination(), &rendered)
                .unwrap_err()
                .to_string();
            assert!(!error.contains("secret") && !error.contains("synthetic.bot.token"));
            server.push(&mut client, interaction());
            assert_eq!(
                client
                    .poll(None, &[destination()], &history())
                    .unwrap()
                    .len(),
                1
            );
            assert!(client.answer_callback("700", "accepted").is_err());
            assert!(client.answer_callback("700", "accepted again").is_err());
            let requests = server.requests();
            assert_eq!(
                requests
                    .iter()
                    .filter(|request| request.method == "POST"
                        && request.path == "/channels/300/messages")
                    .count(),
                1
            );
            assert_eq!(
                requests
                    .iter()
                    .filter(|request| request.path.starts_with("/webhooks/"))
                    .count(),
                1
            );
        }
    }

    #[test]
    fn confirmed_rate_limit_retries_once_within_deadline_for_json_and_multipart() {
        let mut posts = 0;
        let server = Server::new(move |request| {
            if request.method == "POST" && request.path == "/channels/300/messages" {
                posts += 1;
                if posts % 2 == 1 {
                    return Reply {
                        status: 429,
                        extra_headers: "Retry-After: 0.01\r\n".into(),
                        ..Reply::json(json!({"retry_after": 0.005, "global": true}))
                    };
                }
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        client
            .send(
                &destination(),
                &client.render("once", Format::Plain).unwrap().remove(0),
            )
            .unwrap();
        client
            .send_image(&destination(), &Image::from_bytes(png()).unwrap(), None)
            .unwrap();
        let posts = server
            .requests()
            .into_iter()
            .filter(|request| request.method == "POST")
            .collect::<Vec<_>>();
        assert_eq!(posts.len(), 4);
        assert_eq!(posts[0].body, posts[1].body);
        assert_eq!(posts[2].body, posts[3].body);

        let server = Server::new(|request| {
            if request.method == "POST" {
                Reply {
                    status: 429,
                    ..Reply::json(json!({"retry_after": 1.0, "global": false}))
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        client.request_timeout = Duration::from_millis(500);
        assert!(
            client
                .send(
                    &destination(),
                    &client
                        .render("not repeated", Format::Plain)
                        .unwrap()
                        .remove(0)
                )
                .is_err()
        );
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|request| request.method == "POST")
                .count(),
            1
        );
    }

    #[test]
    fn optional_reference_guild_and_nitro_content_keep_authorized_context() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        let question = message("400", "300", "123", "Muxscope question\\:\nChoose");
        let mut current = reply_to(message("401", "300", "42", &"a".repeat(4000)), question);
        current["message_reference"]
            .as_object_mut()
            .unwrap()
            .remove("guild_id");
        current["referenced_message"]
            .as_object_mut()
            .unwrap()
            .remove("guild_id");
        server.push(&mut client, dispatch(current));
        let incoming = client.poll(None, &[destination()], &history()).unwrap();
        assert_eq!(incoming[0].reply_to.as_deref(), Some("400"));
        assert_eq!(incoming[0].text.as_ref().unwrap().len(), 4000);
        assert!(
            client
                .send(
                    &destination(),
                    &Rendered {
                        payload: json!({"content": "a".repeat(2001)})
                    }
                )
                .is_err()
        );
    }

    #[test]
    fn signed_attachment_memory_is_released_only_after_router_acknowledges_update() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        let mut current = message("401", "300", "42", "");
        current["attachments"] = json!([attachment("501", "image/png", png().len())]);
        server.push(&mut client, dispatch(current));
        let first = client.poll(Some(17), &[destination()], &history()).unwrap();
        let id = first[0].photo.as_ref().unwrap().id.clone();
        assert_eq!(
            client.poll(Some(17), &[destination()], &history()).unwrap()[0]
                .photo
                .as_ref()
                .unwrap()
                .id,
            id
        );
        assert!(client.files.contains_key(&id));
        let mut saved = history();
        saved[1].message_id = 401;
        assert!(
            client
                .poll(Some(18), &[destination()], &saved)
                .unwrap()
                .is_empty()
        );
        assert!(!client.files.contains_key(&id));
    }

    #[test]
    fn bad_parent_identity_and_noncanonical_destinations_never_mutate() {
        let server = Server::new(|request| {
            if request.path == "/channels/200" {
                let mut wrong = parent();
                wrong["type"] = json!(15);
                Reply::json(wrong)
            } else {
                ordinary_reply(request)
            }
        });
        assert!(
            Discord::connect_for_test(
                &settings(),
                Arc::new(AtomicBool::new(false)),
                &server.endpoint,
                "synthetic.bot.token"
            )
            .is_err()
        );
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        let rendered = client.render("private", Format::Plain).unwrap().remove(0);
        for target in [
            Destination {
                channel: "201".into(),
                thread: None,
                group: None,
            },
            Destination {
                channel: "200".into(),
                thread: Some("0300".into()),
                group: Some("250".into()),
            },
            Destination {
                channel: "200".into(),
                thread: Some("200".into()),
                group: Some("250".into()),
            },
            Destination {
                channel: "200".into(),
                thread: Some("150".into()),
                group: Some("250".into()),
            },
            Destination {
                group: Some("250".into()),
                ..root()
            },
            Destination {
                group: None,
                ..destination()
            },
            Destination {
                group: Some("150".into()),
                ..destination()
            },
            Destination {
                group: Some("200".into()),
                ..destination()
            },
            Destination {
                group: Some("0250".into()),
                ..destination()
            },
            Destination {
                thread: Some("250".into()),
                ..destination()
            },
        ] {
            assert!(client.send(&target, &rendered).is_err());
        }
        assert!(client.delete_topic(&root()).is_err());
        assert!(client.rename(&root(), "must remain control").is_err());
        for group in [None, Some("150"), Some("200"), Some("0250")] {
            assert!(client.create("topic", group).is_err());
        }
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }

    #[test]
    fn project_creation_preserves_display_name_and_private_setup_permissions() {
        let mut private = overwrites();
        private
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "800", "type": 0, "allow": "0", "deny": "3072"}));
        let expected = private.clone();
        let server = Server::new(move |request| {
            if request.path == "/channels/150" {
                let mut metadata = category();
                metadata["permission_overwrites"] = private.clone();
                Reply::json(metadata)
            } else if request.method == "POST" && request.path == "/guilds/100/channels" {
                let mut metadata = project_category();
                metadata["name"] = request.json()["name"].clone();
                metadata["permission_overwrites"] = private.clone();
                metadata["permission_overwrites"]
                    .as_array_mut()
                    .unwrap()
                    .reverse();
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(client.groups_projects());
        assert_eq!(client.create_group("Project / 日本語").unwrap(), "250");
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations.len(), 1);
        assert_eq!(mutations[0].path, "/guilds/100/channels");
        assert_eq!(
            mutations[0].json(),
            json!({
                "name": "Project / 日本語", "type": 4, "permission_overwrites": expected
            })
        );
        for invalid in ["", " \t ", "project\nname", "nul\0name"] {
            assert!(client.create_group(invalid).is_err());
        }
        assert!(server.requests().is_empty());
    }

    #[test]
    fn colliding_project_display_names_never_adopt_an_existing_category() {
        let mut next = 250;
        let server = Server::new(move |request| {
            if request.method == "POST" && request.path == "/guilds/100/channels" {
                let mut metadata = project_category();
                metadata["id"] = json!(next.to_string());
                metadata["name"] = request.json()["name"].clone();
                next += 1;
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let prefix = "日".repeat(100);
        let first = client.create_group(&format!("{prefix}a")).unwrap();
        let second = client.create_group(&format!("{prefix}b")).unwrap();
        assert_eq!((first.as_str(), second.as_str()), ("250", "251"));
        let requests = server.requests();
        let creations = requests
            .iter()
            .filter(|request| request.method == "POST")
            .collect::<Vec<_>>();
        assert_eq!(creations.len(), 2);
        assert_eq!(creations[0].json()["name"], prefix);
        assert_eq!(creations[1].json()["name"], prefix);
        assert!(
            !requests
                .iter()
                .any(|request| request.method == "GET" && request.path == "/guilds/100/channels")
        );
    }

    #[test]
    fn project_creation_rejects_unconfirmed_identity_privacy_and_name_without_replay() {
        let mut cases = vec![
            ("id", json!("0250")),
            ("id", json!("150")),
            ("id", json!("200")),
            ("id", Value::Null),
            ("guild_id", json!("101")),
            ("type", json!(0)),
            ("name", json!("different project")),
        ];
        cases.extend(
            unsafe_overwrites()
                .into_iter()
                .map(|value| ("permission_overwrites", value)),
        );
        let mut changed = overwrites();
        changed[0]["deny"] = json!("3072");
        cases.push(("permission_overwrites", changed));
        for (key, value) in cases {
            let server = Server::new(move |request| {
                if request.method == "POST" && request.path == "/guilds/100/channels" {
                    let mut metadata = project_category();
                    metadata[key] = value.clone();
                    Reply::json(metadata)
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            assert!(client.create_group("Project / 日本語").is_err(), "{key}");
            let mutations = server
                .requests()
                .into_iter()
                .filter(|request| request.method != "GET")
                .collect::<Vec<_>>();
            assert_eq!(mutations.len(), 1, "{key}");
            assert_eq!(mutations[0].method, "POST");
            assert_eq!(mutations[0].path, "/guilds/100/channels");
        }
    }

    #[test]
    fn uncertain_project_creation_is_not_replayed_or_deleted() {
        for failure in ["disconnect", "invalid", "server-error"] {
            let server = Server::new(move |request| {
                if request.method == "POST" && request.path == "/guilds/100/channels" {
                    match failure {
                        "disconnect" => Reply {
                            disconnect: true,
                            ..Reply::json(Value::Null)
                        },
                        "invalid" => Reply::bytes(b"private response".to_vec(), "application/json"),
                        _ => Reply {
                            status: 503,
                            ..Reply::json(Value::Null)
                        },
                    }
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            let error = client
                .create_group("Project / 日本語")
                .unwrap_err()
                .to_string();
            assert!(!error.contains("private response"));
            let mutations = server
                .requests()
                .into_iter()
                .filter(|request| request.method != "GET")
                .collect::<Vec<_>>();
            assert_eq!(mutations.len(), 1);
            assert_eq!(mutations[0].method, "POST");
        }
    }

    #[test]
    fn project_category_identity_is_pinned_without_name_adoption() {
        for (key, value) in [
            ("id", json!("251")),
            ("guild_id", json!("101")),
            ("type", json!(0)),
        ] {
            let server = Server::new(move |request| {
                if request.path == "/channels/250" {
                    let mut metadata = project_category();
                    metadata[key] = value.clone();
                    Reply::json(metadata)
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            assert!(client.create("topic", Some("250")).is_err());
            let rendered = client.render("private", Format::Plain).unwrap().remove(0);
            assert!(client.send(&destination(), &rendered).is_err());
            client.push_event_for_test(interaction());
            client.mark_dirty("300");
            assert!(
                client
                    .poll(None, &[destination()], &history())
                    .unwrap()
                    .is_empty()
            );
            assert!(
                server
                    .requests()
                    .iter()
                    .all(|request| request.method == "GET")
            );
        }
    }

    #[test]
    fn history_and_callbacks_use_saved_group_not_event_metadata_or_category_name() {
        let server = Server::new(|request| {
            if request.path == "/channels/251" {
                let mut metadata = project_category();
                metadata["id"] = json!("251");
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let wrong = Destination {
            group: Some("251".into()),
            ..destination()
        };
        let rendered = client.render("private", Format::Plain).unwrap().remove(0);
        assert!(client.send(&wrong, &rendered).is_err());
        let mut event = interaction();
        event["d"]["parent_id"] = json!("251");
        event["d"]["channel"] = json!({"id": "300", "parent_id": "251"});
        client.push_event_for_test(event.clone());
        client.mark_dirty("300");
        assert!(client.poll(None, &[wrong], &history()).unwrap().is_empty());
        client.push_event_for_test(event);
        let incoming = client.poll(None, &[destination()], &history()).unwrap();
        assert_eq!(incoming.len(), 1);
        assert_eq!(incoming[0].destination, destination());
        assert_eq!(client.interactions["700"].destination, destination());
        server.push(
            &mut client,
            dispatch(message("401", "300", "42", "bound input")),
        );
        client.prefer_dirty = true;
        let incoming = client.poll(Some(1), &[destination()], &history()).unwrap();
        assert_eq!(incoming.len(), 1);
        assert_eq!(incoming[0].destination, destination());
        assert_eq!(
            incoming[0].history.as_ref().unwrap().destination,
            destination()
        );
    }

    #[test]
    fn creation_copies_verified_category_overwrites_without_widening_access() {
        let mut restrictive = overwrites();
        restrictive
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "800", "type": 0, "allow": "0", "deny": "3072"}));
        let expected = restrictive.clone();
        let server = Server::new(move |request| {
            if request.path == "/channels/250" {
                let mut metadata = project_category();
                metadata["permission_overwrites"] = restrictive.clone();
                Reply::json(metadata)
            } else if request.method == "POST" && request.path == "/guilds/100/channels" {
                let mut metadata = conversation_metadata();
                let payload = request.json();
                metadata["name"] = payload["name"].clone();
                metadata["permission_overwrites"] = payload["permission_overwrites"].clone();
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert_eq!(
            client.create("✓ Проект / 日本語", Some("250")).unwrap(),
            destination()
        );
        let requests = server.requests();
        let payload = requests
            .iter()
            .find(|request| request.method == "POST")
            .unwrap()
            .json();
        assert_eq!(payload["permission_overwrites"], expected);
        assert_eq!(payload["name"], "✓-проект-日本語");
        assert_eq!(payload["parent_id"], "250");
        assert_eq!(payload["type"], 0);
    }

    #[test]
    fn normalized_unicode_and_status_names_confirm_without_repeated_renames() {
        let current = Arc::new(Mutex::new("initial".to_owned()));
        let stored = current.clone();
        let server = Server::new(move |request| {
            if request.path == "/channels/300" {
                if request.method == "PATCH" {
                    let requested = request.json()["name"].as_str().unwrap().to_owned();
                    // Exercise equivalent API casing/spacing on receipt and next GET.
                    *stored.lock() = requested.to_uppercase().replace('-', " ");
                }
                let mut metadata = conversation_metadata();
                metadata["name"] = json!(stored.lock().clone());
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(matches!(
            client.rename(&destination(), "▶ Проект / 日本語").unwrap(),
            RenameOutcome::Applied
        ));
        assert!(matches!(
            client.rename(&destination(), "▶ проект-日本語").unwrap(),
            RenameOutcome::Applied
        ));
        assert_eq!(*current.lock(), "▶ ПРОЕКТ 日本語");
        assert!(matches!(
            client.rename(&destination(), "? Проект / 日本語").unwrap(),
            RenameOutcome::Applied
        ));
        assert!(matches!(
            client.rename(&destination(), "? проект-日本語").unwrap(),
            RenameOutcome::Applied
        ));
        assert_eq!(*current.lock(), "❓ ПРОЕКТ 日本語");
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations.len(), 2);
        assert_eq!(mutations[0].json()["name"], "▶-проект-日本語");
        assert_eq!(mutations[1].json()["name"], "❓-проект-日本語");
        for glyph in ["✓", "⚠", "○", "■"] {
            assert_eq!(
                channel_name(&format!("{glyph} Project / Title")).unwrap(),
                format!("{glyph}-project-title")
            );
        }
        assert_eq!(channel_name(&"日".repeat(128)).unwrap(), "日".repeat(100));
        for invalid in ["", " \t ", "private\nname", "nul\0name"] {
            assert!(client.create(invalid, Some("250")).is_err());
        }
        assert!(server.requests().is_empty());
    }

    fn unsafe_overwrites() -> Vec<Value> {
        let mut cases = vec![Value::Null, json!({}), json!([])];
        for index in 0..3 {
            let mut missing = overwrites();
            missing.as_array_mut().unwrap().remove(index);
            cases.push(missing);
        }
        for (index, key, value) in [
            (0, "allow", json!("1024")),
            (0, "deny", json!("0")),
            (1, "type", json!(0)),
            (2, "allow", json!("0")),
            (2, "deny", json!("1024")),
            (0, "id", json!("0100")),
            (0, "type", json!("0")),
            (0, "type", json!(2)),
            (0, "allow", json!(0)),
            (0, "allow", json!(null)),
            (0, "allow", json!("")),
            (0, "allow", json!("-1")),
            (0, "allow", json!("18446744073709551616")),
            (0, "deny", json!("view_channel")),
        ] {
            let mut malformed = overwrites();
            malformed[index][key] = value;
            cases.push(malformed);
        }
        for kind in [0, 1] {
            let mut public = overwrites();
            public
                .as_array_mut()
                .unwrap()
                .push(json!({"id": "800", "type": kind, "allow": "1024", "deny": "0"}));
            cases.push(public);
        }
        let mut duplicate = overwrites();
        let owner = duplicate[1].clone();
        duplicate.as_array_mut().unwrap().push(owner);
        cases.push(duplicate);
        let mut missing_bits = overwrites();
        missing_bits[1].as_object_mut().unwrap().remove("deny");
        cases.push(missing_bits);
        cases
    }

    #[test]
    fn nonprivate_or_malformed_permissions_fail_closed_on_every_channel_boundary() {
        for path in [
            "/channels/150",
            "/channels/200",
            "/channels/250",
            "/channels/300",
        ] {
            for permissions in unsafe_overwrites() {
                let changed = Arc::new(AtomicBool::new(false));
                let active = changed.clone();
                let server = Server::new(move |request| {
                    if request.path == path && active.load(Ordering::Relaxed) {
                        let mut metadata = match path {
                            "/channels/150" => category(),
                            "/channels/200" => parent(),
                            "/channels/250" => project_category(),
                            _ => conversation_metadata(),
                        };
                        metadata["permission_overwrites"] = permissions.clone();
                        Reply::json(metadata)
                    } else {
                        ordinary_reply(request)
                    }
                });
                let mut client = server.connect();
                changed.store(true, Ordering::Relaxed);
                let rendered = client.render("private", Format::Plain).unwrap().remove(0);
                assert!(client.send(&destination(), &rendered).is_err(), "{path}");
                assert!(client.rename(&destination(), "new name").is_err(), "{path}");
                assert!(client.delete_topic(&destination()).is_err(), "{path}");
                if path != "/channels/300" {
                    assert!(client.create("private", Some("250")).is_err(), "{path}");
                }
                if matches!(path, "/channels/150" | "/channels/200") {
                    assert!(client.create_group("Project").is_err(), "{path}");
                    assert!(client.send(&root(), &rendered).is_err(), "{path}");
                    assert!(
                        Discord::connect_for_test(
                            &settings(),
                            Arc::new(AtomicBool::new(false)),
                            &server.endpoint,
                            "synthetic.bot.token"
                        )
                        .is_err(),
                        "{path}"
                    );
                }
                client.push_event_for_test(interaction());
                client.push_event_for_test(dispatch(message("401", "300", "42", "private input")));
                assert!(
                    client
                        .poll(None, &[destination()], &history())
                        .unwrap()
                        .is_empty()
                );
                assert!(
                    server
                        .requests()
                        .iter()
                        .all(|request| request.method == "GET"),
                    "{path}"
                );
            }
        }
    }

    #[test]
    fn category_and_control_identity_are_rechecked_before_mutation() {
        for (path, key, value) in [
            ("/channels/150", "id", json!("151")),
            ("/channels/150", "guild_id", json!("101")),
            ("/channels/150", "type", json!(0)),
            ("/channels/200", "id", json!("201")),
            ("/channels/200", "guild_id", json!("101")),
            ("/channels/200", "type", json!(11)),
            ("/channels/200", "parent_id", json!("151")),
            ("/channels/200", "parent_id", Value::Null),
        ] {
            let changed = Arc::new(AtomicBool::new(false));
            let active = changed.clone();
            let server = Server::new(move |request| {
                if request.path == path && active.load(Ordering::Relaxed) {
                    let mut metadata = if path == "/channels/150" {
                        category()
                    } else {
                        parent()
                    };
                    metadata[key] = value.clone();
                    Reply::json(metadata)
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            changed.store(true, Ordering::Relaxed);
            assert!(
                client.create("private", Some("250")).is_err(),
                "{path} {key}"
            );
            assert!(client.delete_topic(&destination()).is_err(), "{path} {key}");
            assert!(
                client
                    .send(
                        &root(),
                        &client.render("private", Format::Plain).unwrap()[0]
                    )
                    .is_err()
            );
            assert!(
                Discord::connect_for_test(
                    &settings(),
                    Arc::new(AtomicBool::new(false)),
                    &server.endpoint,
                    "synthetic.bot.token"
                )
                .is_err()
            );
            assert!(
                server
                    .requests()
                    .iter()
                    .all(|request| request.method == "GET")
            );
        }
    }

    #[test]
    fn moved_unmarked_spoofed_and_old_thread_channels_are_never_managed() {
        for (key, value) in [
            ("id", json!("301")),
            ("guild_id", json!("101")),
            ("parent_id", json!("200")),
            ("parent_id", json!("150")),
            ("parent_id", json!("251")),
            ("type", json!(11)),
            ("type", json!(4)),
            ("topic", Value::Null),
            ("topic", json!("not managed")),
            ("topic", json!("muxscope:channels:999:42:100:150:200")),
            ("topic", json!("muxscope:channels:123:43:100:150:200")),
            ("topic", json!("muxscope:channels:123:42:101:150:200")),
            ("topic", json!("muxscope:channels:123:42:100:151:200")),
            ("topic", json!("muxscope:channels:123:42:100:150:201")),
            ("topic", json!("muxscope:channels:123:42:100:150:200 extra")),
        ] {
            let server = Server::new(move |request| {
                if request.path == "/channels/300" {
                    let mut metadata = conversation_metadata();
                    metadata[key] = value.clone();
                    Reply::json(metadata)
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            let rendered = client.render("private", Format::Plain).unwrap().remove(0);
            assert!(client.send(&destination(), &rendered).is_err(), "{key}");
            assert!(client.rename(&destination(), "new name").is_err(), "{key}");
            assert!(client.delete_topic(&destination()).is_err(), "{key}");
            assert!(
                client.edit(&destination(), "400", &rendered).is_err(),
                "{key}"
            );
            assert!(
                client.clear_keyboard(&destination(), "400").is_err(),
                "{key}"
            );
            assert!(
                client
                    .send_image(&destination(), &Image::from_bytes(png()).unwrap(), None)
                    .is_err()
            );
            client.push_event_for_test(interaction());
            client.push_event_for_test(dispatch(message("401", "300", "42", "private input")));
            assert!(
                client
                    .poll(None, &[destination()], &history())
                    .unwrap()
                    .is_empty()
            );
            assert!(
                server
                    .requests()
                    .iter()
                    .all(|request| request.method == "GET")
            );
        }
    }

    #[test]
    fn exact_ownership_marker_cannot_adopt_an_unbound_channel() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        server.push(
            &mut client,
            dispatch(message("401", "300", "42", "/delete")),
        );
        client.push_event_for_test(interaction());
        // Even a stored history cursor is not binding authority.
        assert!(client.poll(None, &[], &history()).unwrap().is_empty());
        assert!(server.requests().iter().all(|request| {
            request.method == "GET" && !request.path.starts_with("/channels/300")
        }));
    }

    #[test]
    fn channel_creation_receipt_must_confirm_privacy_scope_and_name() {
        for (key, value) in [
            ("id", json!("200")),
            ("id", json!("150")),
            ("type", json!(11)),
            ("parent_id", json!("200")),
            ("parent_id", json!("150")),
            ("parent_id", json!("251")),
            ("guild_id", json!("101")),
            ("topic", json!("unrelated")),
            ("permission_overwrites", json!([])),
            ("name", json!("unrelated")),
        ] {
            let server = Server::new(move |request| {
                if request.method == "POST" && request.path == "/guilds/100/channels" {
                    let mut created = conversation_metadata();
                    created[key] = value.clone();
                    Reply::json(created)
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            assert!(client.create("topic", Some("250")).is_err(), "{key}");
            let mutations = server
                .requests()
                .into_iter()
                .filter(|request| request.method != "GET")
                .collect::<Vec<_>>();
            assert_eq!(mutations.len(), 1, "{key}");
            assert_eq!(mutations[0].path, "/guilds/100/channels");
            assert_eq!(mutations[0].method, "POST");
        }
    }

    #[test]
    fn uncertain_channel_create_and_delete_are_not_replayed_or_cleaned_up() {
        for failure in ["disconnect", "invalid", "server-error", "wrong-receipt"] {
            let server = Server::new(move |request| {
                if (request.method == "POST" && request.path == "/guilds/100/channels")
                    || request.method == "DELETE"
                {
                    match failure {
                        "disconnect" => Reply {
                            disconnect: true,
                            ..Reply::json(Value::Null)
                        },
                        "invalid" => {
                            Reply::bytes(b"private invalid response".to_vec(), "application/json")
                        }
                        "server-error" => Reply {
                            status: 503,
                            ..Reply::json(Value::Null)
                        },
                        _ => {
                            let mut metadata = conversation_metadata();
                            metadata["topic"] = json!("unrelated");
                            Reply::json(metadata)
                        }
                    }
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            let error = client.create("topic", Some("250")).unwrap_err().to_string();
            assert!(!error.contains("private invalid response"));
            assert!(client.delete_topic(&destination()).is_err());
            // An absent Gateway channel event never deletes or recreates anything.
            assert!(
                client
                    .poll(None, &[destination()], &history())
                    .unwrap()
                    .is_empty()
            );
            let mutations = server
                .requests()
                .into_iter()
                .filter(|request| request.method != "GET")
                .collect::<Vec<_>>();
            assert_eq!(mutations.len(), 2, "{failure}");
            assert_eq!(mutations[0].method, "POST");
            assert_eq!(mutations[0].path, "/guilds/100/channels");
            assert_eq!(mutations[1].method, "DELETE");
            assert_eq!(mutations[1].path, "/channels/300");
        }
    }

    #[test]
    fn renamed_channel_receipt_cannot_change_ownership_or_privacy() {
        for key in [
            "id",
            "guild_id",
            "parent_id",
            "type",
            "name",
            "topic",
            "permission_overwrites",
        ] {
            let server = Server::new(move |request| {
                if request.method == "PATCH" && request.path == "/channels/300" {
                    let mut metadata = conversation_metadata();
                    metadata["name"] = request.json()["name"].clone();
                    metadata[key] = Value::Null;
                    Reply::json(metadata)
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            assert!(matches!(
                client.rename(&destination(), "new title").unwrap(),
                RenameOutcome::Uncertain
            ));
            let mutations = server
                .requests()
                .into_iter()
                .filter(|request| request.method != "GET")
                .collect::<Vec<_>>();
            assert_eq!(mutations.len(), 1);
            assert_eq!(mutations[0].method, "PATCH");
        }
    }

    #[test]
    fn rejected_renames_defer_without_blocking_messages_or_fresh_renames() {
        for (failure, expected_delay, rejected_patches) in [
            ("long", Duration::from_secs(600), 1),
            ("repeated", Duration::ZERO, 2),
            ("malformed", UNKNOWN_RATE_LIMIT_DELAY, 1),
            ("invalid-delay", UNKNOWN_RATE_LIMIT_DELAY, 1),
            ("oversized-delay", Duration::MAX, 1),
        ] {
            let mut patches = 0;
            let server = Server::new(move |request| {
                if request.method == "PATCH" && request.path == "/channels/300" {
                    patches += 1;
                    if patches <= rejected_patches {
                        return match failure {
                            "malformed" => Reply {
                                status: 429,
                                ..Reply::bytes(
                                    b"private malformed receipt".to_vec(),
                                    "application/json",
                                )
                            },
                            _ => Reply {
                                status: 429,
                                ..Reply::json(json!({
                                    "retry_after": match failure {
                                        "long" => 600.0,
                                        "repeated" => 0.0,
                                        "oversized-delay" => 1e30,
                                        _ => -1.0,
                                    },
                                    "global": false,
                                }))
                            },
                        };
                    }
                }
                ordinary_reply(request)
            });
            let mut client = server.connect();
            let outcome = client.rename(&destination(), "new title").unwrap();
            assert!(
                matches!(outcome, RenameOutcome::Deferred(delay) if delay == expected_delay),
                "{failure}"
            );
            let requests = server.requests();
            assert_eq!(
                requests
                    .iter()
                    .filter(|request| request.method == "PATCH")
                    .count(),
                rejected_patches,
                "{failure}"
            );
            let message = client
                .render("still live", Format::Plain)
                .unwrap()
                .remove(0);
            client.send(&destination(), &message).unwrap();
            assert!(matches!(
                client.rename(&destination(), "latest title").unwrap(),
                RenameOutcome::Applied
            ));
            let requests = server.requests();
            let patch = requests
                .iter()
                .find(|request| request.method == "PATCH")
                .unwrap();
            assert_eq!(patch.json()["name"], "latest-title");
            assert_eq!(
                requests
                    .iter()
                    .filter(|request| request.method == "PATCH")
                    .count(),
                1
            );
        }
    }

    #[test]
    fn rename_preflight_failure_does_not_send_or_poison_a_fresh_attempt() {
        let mut failed = false;
        let server = Server::new(move |request| {
            if request.method == "GET" && request.path == "/channels/300" && !failed {
                failed = true;
                return Reply {
                    status: 503,
                    ..Reply::json(json!({"message": "private upstream failure"}))
                };
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        let error = client
            .rename(&destination(), "new title")
            .unwrap_err()
            .to_string();
        assert!(!error.contains("private upstream failure"));
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
        assert!(matches!(
            client.rename(&destination(), "new title").unwrap(),
            RenameOutcome::Applied
        ));
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|request| request.method == "PATCH")
                .count(),
            1
        );
    }

    #[test]
    fn dropped_rename_receipt_is_uncertain_and_confirmed_only_by_reading() {
        let mut current = conversation_metadata();
        let server = Server::new(move |request| {
            if request.path == "/channels/300" {
                if request.method == "PATCH" {
                    current["name"] = request.json()["name"].clone();
                    return Reply {
                        disconnect: true,
                        ..Reply::json(Value::Null)
                    };
                }
                if request.method == "GET" {
                    return Reply::json(current.clone());
                }
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        assert!(matches!(
            client.rename(&destination(), "▶ Проект / 日本語").unwrap(),
            RenameOutcome::Uncertain
        ));
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|request| request.method == "PATCH")
                .count(),
            1
        );
        assert!(
            client
                .confirm_rename(&destination(), "▶ ПРОЕКТ 日本語")
                .unwrap()
        );
        assert!(
            !client
                .confirm_rename(&destination(), "different title")
                .unwrap()
        );
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }

    #[test]
    fn rename_confirmation_requires_exact_current_private_group_and_channel() {
        for (path, key) in [
            ("/channels/250", "id"),
            ("/channels/250", "permission_overwrites"),
            ("/channels/300", "id"),
            ("/channels/300", "guild_id"),
            ("/channels/300", "parent_id"),
            ("/channels/300", "topic"),
            ("/channels/300", "permission_overwrites"),
        ] {
            let server = Server::new(move |request| {
                if request.method == "GET" && request.path == path {
                    let mut metadata = if path == "/channels/250" {
                        project_category()
                    } else {
                        conversation_metadata()
                    };
                    metadata[key] = Value::Null;
                    return Reply::json(metadata);
                }
                ordinary_reply(request)
            });
            let mut client = server.connect();
            assert!(
                client.confirm_rename(&destination(), "topic").is_err(),
                "{path} {key}"
            );
            assert!(
                server
                    .requests()
                    .iter()
                    .all(|request| request.method == "GET")
            );
        }
    }

    #[test]
    fn unconfirmed_rename_response_never_replays_the_patch() {
        for failure in ["invalid", "server-error"] {
            let server = Server::new(move |request| {
                if request.method == "PATCH" && request.path == "/channels/300" {
                    return if failure == "invalid" {
                        Reply::bytes(b"private invalid receipt".to_vec(), "application/json")
                    } else {
                        Reply {
                            status: 503,
                            ..Reply::json(Value::Null)
                        }
                    };
                }
                ordinary_reply(request)
            });
            let mut client = server.connect();
            assert!(matches!(
                client.rename(&destination(), "new title").unwrap(),
                RenameOutcome::Uncertain
            ));
            assert_eq!(
                server
                    .requests()
                    .iter()
                    .filter(|request| request.method == "PATCH")
                    .count(),
                1
            );
        }
    }

    fn dashboard_panel(marker: &str) -> Rendered {
        let mut panel = components::message(vec![components::container(
            vec![
                components::text("## Dashboard\nReady"),
                json!({"type": 1, "components": [
                    {"type": 2, "style": 2, "label": "Refresh", "custom_id": "d:refresh"}
                ]}),
                json!({"type": 1, "components": [{
                    "type": 3, "custom_id": presentation::DASHBOARD_SELECT_ID,
                    "options": [{"label": "Project /one", "value": "d:view:p250:0"}]
                }]}),
                components::text(marker),
            ],
            Some(123),
        )]);
        panel.payload["_muxscope_status"] = json!(true);
        panel
    }

    fn view_receipt() -> Value {
        let mut receipt = message("800", "200", "123", "");
        receipt["components"] =
            dashboard_panel(components::VIEW_MARKER).payload["components"].clone();
        receipt["flags"] = json!(components::FLAG | 4 | 64);
        receipt["webhook_id"] = json!("123");
        receipt
    }

    fn dashboard_event(source: Value) -> Value {
        let mut event = interaction();
        event["d"]["channel_id"] = json!("200");
        event["d"]["message"] = source;
        event["d"]["data"] = json!({"component_type": 3,
            "custom_id": presentation::DASHBOARD_SELECT_ID, "values": ["d:view:p250:0"]});
        event
    }

    #[test]
    fn legacy_status_upgrades_same_id_and_never_removes_v2_or_prior_flags() {
        let mut current = message("400", "300", "123", "Historical status");
        current["embeds"] = json!([{"footer": {"text": "Muxscope agent status"}}]);
        current["flags"] = json!(4096);
        current["pinned"] = json!(true);
        let server = Server::new(move |request| {
            match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/channels/300/messages/400") => Reply::json(current.clone()),
                ("PATCH", "/channels/300/messages/400") => {
                    let sent = request.json();
                    if sent.get("sticker_ids").is_some() {
                        return Reply {
                            status: 403,
                            ..Reply::json(
                                json!({"code":50080,"message":"Cannot edit stickers within a message"}),
                            )
                        };
                    }
                    assert_eq!(sent["flags"], components::FLAG | 4096 | 4);
                    assert!(sent["content"].is_null());
                    assert_eq!(sent["embeds"], json!([]));
                    current = status_receipt(&sent);
                    Reply::json(current.clone())
                }
                _ => ordinary_reply(request),
            }
        });
        let mut client = server.connect();
        assert!(
            client
                .reconcile_status(&destination(), "400", &status_rendered())
                .unwrap()
        );
        assert!(
            client
                .reconcile_status(&destination(), "400", &status_rendered())
                .unwrap()
        );
        let requests = server.requests();
        assert_eq!(requests.iter().filter(|r| r.method == "PATCH").count(), 1);
        assert!(requests.iter().all(|r| r.method != "POST"));
        let mut edit = status_rendered().payload;
        prepare_edit(&mut edit, &json!({"flags": components::FLAG | 4096}));
        assert_eq!(edit["flags"], components::FLAG | 4096 | 4);
        assert!(edit.get("content").is_none());
    }

    #[test]
    fn recursive_receipt_normalization_preserves_actions_and_visible_state() {
        let panel = dashboard_panel(components::DASHBOARD_MARKER);
        let mut receipt = panel.payload.clone();
        receipt["components"][0]["id"] = json!(19);
        receipt["components"][0]["spoiler"] = json!(false);
        receipt["components"][0]["components"][0]["content"] = json!(" \n## Dashboard\nReady\n ");
        receipt["components"][0]["components"][1]["id"] = json!(25);
        receipt["components"][0]["components"][1]["components"][0]["disabled"] = json!(false);
        receipt["components"][0]["components"][2]["components"][0]["min_values"] = json!(1);
        receipt["components"][0]["components"][2]["components"][0]["max_values"] = json!(1);
        receipt["components"][0]["components"][2]["components"][0]["options"][0]["default"] =
            json!(false);
        assert!(status_matches(&receipt, &panel.payload, "100"));
        assert!(has_control(
            &receipt,
            presentation::DASHBOARD_SELECT_ID,
            "d:view:p250:0"
        ));
        assert!(!has_control(
            &receipt,
            presentation::DASHBOARD_SELECT_ID,
            "d:view:p999:0"
        ));
        receipt["components"][0]["components"][2]["components"][0]["options"][0]["value"] =
            json!("d:view:p250:1");
        assert!(!status_matches(&receipt, &panel.payload, "100"));
        receipt["components"][0]["components"][0]["content"] = json!("Unavailable");
        assert!(!status_matches(&receipt, &panel.payload, "100"));
    }

    #[test]
    fn private_views_require_fresh_origin_receipt_owner_scope_and_live_controls() {
        for case in [
            "valid",
            "changed",
            "foreign-author",
            "foreign-webhook",
            "missing",
            "expired",
            "unknown",
            "nonowner",
        ] {
            let server = Server::new(move |request| {
                if request.path == "/webhooks/123/origin-token/messages/800" {
                    let mut receipt = view_receipt();
                    match case {
                        "changed" => {
                            receipt["components"][0]["components"][2]["components"][0]["options"]
                                [0]["value"] = json!("d:view:p999:0")
                        }
                        "foreign-author" => receipt["author"]["id"] = json!("42"),
                        "foreign-webhook" => receipt["webhook_id"] = json!("999"),
                        "missing" => {
                            return Reply {
                                status: 404,
                                ..Reply::json(Value::Null)
                            };
                        }
                        _ => {}
                    }
                    return Reply::json(receipt);
                }
                ordinary_reply(request)
            });
            let mut client = server.connect();
            if case != "unknown" {
                client.views.insert(
                    "800".into(),
                    PrivateView {
                        token: "origin-token".into(),
                        expires: if case == "expired" {
                            Instant::now() - Duration::from_secs(1)
                        } else {
                            Instant::now() + MEMORY_LIFETIME
                        },
                        receipt: view_receipt(),
                    },
                );
            }
            let mut event = dashboard_event(view_receipt());
            if case == "nonowner" {
                event["d"]["member"]["user"]["id"] = json!("43");
            }
            let incoming = client.decode(&event, &root(), false).unwrap();
            assert_eq!(incoming.is_some(), case == "valid", "{case}");
            assert_eq!(client.is_private_view("700"), case == "valid", "{case}");
            assert!(!client.is_private_view("800"));
            let requests = server.requests();
            assert!(
                requests
                    .iter()
                    .all(|r| !r.path.contains("/channels/200/messages/800"))
            );
            for request in requests.iter().filter(|r| r.path.starts_with("/webhooks/")) {
                assert!(
                    !request
                        .headers
                        .to_ascii_lowercase()
                        .contains("authorization:")
                );
                if request.method == "POST" {
                    assert_eq!(request.json()["flags"], components::FLAG | 4 | 64);
                    assert!(!has_any_controls(&request.json()));
                }
            }
            if case != "valid" && case != "nonowner" {
                assert!(client.decode(&event, &root(), false).unwrap().is_none());
                assert!(server.requests().iter().all(|r| r.method != "POST"));
            }
        }
    }

    #[test]
    fn private_view_followup_consumed_before_uncertain_response_and_feedback_is_bounded() {
        let server = Server::new(|request| {
            if request.method == "GET" && request.path == "/channels/200/messages/400" {
                let mut receipt = message("400", "200", "123", "");
                let panel = dashboard_panel(components::DASHBOARD_MARKER);
                receipt["components"] = panel.payload["components"].clone();
                receipt["flags"] = panel.payload["flags"].clone();
                return Reply::json(receipt);
            }
            if request.method == "POST" && request.path.starts_with("/webhooks/") {
                return Reply {
                    disconnect: true,
                    ..Reply::json(Value::Null)
                };
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        let mut source = view_receipt();
        source["id"] = json!("400");
        source.as_object_mut().unwrap().remove("webhook_id");
        source["flags"] = json!(components::FLAG);
        source["components"] =
            dashboard_panel(components::DASHBOARD_MARKER).payload["components"].clone();
        assert!(
            client
                .decode(&dashboard_event(source.clone()), &root(), false)
                .unwrap()
                .is_some()
        );
        let view = dashboard_panel(components::VIEW_MARKER);
        assert!(client.answer_view("700", &view).is_err());
        assert!(client.answer_view("700", &view).is_err());
        assert!(
            client
                .decode(&dashboard_event(source), &root(), false)
                .unwrap()
                .is_none()
        );
        assert!(client.views.is_empty());
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|r| r.method == "POST")
                .count(),
            1
        );
        for id in 1..MAX_CALLBACKS {
            client
                .view_feedback
                .insert(id.to_string(), Instant::now() + MEMORY_LIFETIME);
        }
        client.reject_view("999", "not-used");
        assert_eq!(client.view_feedback.len(), MAX_CALLBACKS);
        assert!(server.requests().is_empty());
    }

    #[test]
    fn rich_image_context_keeps_caption_and_downloads_native_component_attachments() {
        let server = Server::new(|request| {
            if request.path == "/cdn/300/501" {
                Reply::bytes(png(), "image/png")
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let source = gallery_message();
        server.push(
            &mut client,
            dispatch(reply_to(
                message("402", "300", "42", "Use this image"),
                source.clone(),
            )),
        );
        let incoming = client.poll(None, &[destination()], &history()).unwrap();
        assert_eq!(incoming.len(), 1);
        assert!(incoming[0].authorized);
        assert_eq!(incoming[0].text.as_deref(), Some("Use this image"));
        let replied = incoming[0].reply_photo.as_ref().unwrap();
        assert_eq!(replied.caption.as_deref(), Some("Literal *caption*"));
        assert_eq!(replied.photo.unique_id, "300:501");
        assert_eq!(replied.photo.size, None);
        assert_eq!(client.download(&replied.photo).unwrap().bytes(), png());

        let mut proxy = source.clone();
        let media = &mut proxy["components"][1]["items"][0]["media"];
        media["proxy_url"] = media["url"].clone();
        media["url"] = json!("attachment://image.png");
        proxy["components"].as_array_mut().unwrap().remove(0);
        let content = client.content(&proxy, "300", true).unwrap();
        assert!(content.text.is_none());
        assert_eq!(
            client
                .download(content.photo.as_ref().unwrap())
                .unwrap()
                .bytes(),
            png()
        );
        assert!(
            server
                .requests()
                .iter()
                .filter(|request| request.path.starts_with("/cdn/"))
                .all(|request| !request
                    .headers
                    .to_ascii_lowercase()
                    .contains("authorization:"))
        );

        for (index, failure) in [
            "identity",
            "unresolved",
            "multiple",
            "missing-id",
            "mime",
            "unrelated-file",
            "empty-gallery",
        ]
        .iter()
        .enumerate()
        {
            let mut invalid = source.clone();
            let gallery = &mut invalid["components"][1];
            match *failure {
                "identity" => gallery["items"][0]["media"]["attachment_id"] = json!("999"),
                "unresolved" => {
                    gallery["items"][0]["media"]["url"] = json!("attachment://image.png")
                }
                "multiple" => {
                    let item = gallery["items"][0].clone();
                    gallery["items"].as_array_mut().unwrap().push(item);
                }
                "missing-id" => {
                    gallery["items"][0]["media"]
                        .as_object_mut()
                        .unwrap()
                        .remove("attachment_id");
                }
                "mime" => gallery["items"][0]["media"]["content_type"] = json!("text/html"),
                "unrelated-file" => {
                    invalid["attachments"] = json!([attachment("502", "image/png", png().len())])
                }
                _ => invalid["components"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"type": 12, "items": []})),
            }
            server.push(
                &mut client,
                dispatch(reply_to(
                    message(
                        &(403 + index).to_string(),
                        "300",
                        "42",
                        "Must retain the referenced image",
                    ),
                    invalid,
                )),
            );
        }
        let offset = Some(incoming[0].sequence + 1);
        let mut cursors = history();
        cursors[1].message_id = 402;
        let mut rejected = client.poll(offset, &[destination()], &cursors).unwrap();
        if rejected.is_empty() {
            rejected = client.poll(offset, &[destination()], &cursors).unwrap();
        }
        assert_eq!(rejected.len(), 7);
        assert!(rejected.iter().all(|item| !item.authorized));
    }

    #[test]
    fn native_gallery_download_validates_http_type_bytes_and_unknown_size() {
        for failure in ["type", "bytes", "size"] {
            let server = Server::new(move |request| {
                if request.path == "/cdn/300/501" {
                    match failure {
                        "type" => Reply::bytes(png(), "text/html"),
                        "bytes" => Reply::bytes(png(), "image/jpeg"),
                        _ => Reply::bytes(vec![0; MAX_IMAGE_BYTES + 1], "image/png"),
                    }
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            let content = client.content(&gallery_message(), "300", true).unwrap();
            let photo = content.photo.unwrap();
            assert!(client.download(&photo).is_err(), "{failure}");
            assert_eq!(
                server
                    .requests()
                    .iter()
                    .filter(|request| request.path.starts_with("/cdn/"))
                    .count(),
                1
            );
        }
    }

    #[test]
    fn unconfirmed_native_gallery_identity_never_replays_the_upload() {
        let server = Server::new(|request| {
            if request.headers.contains("multipart/form-data") {
                let mut response: Value =
                    serde_json::from_slice(&ordinary_reply(request).body).unwrap();
                let gallery = response["components"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|node| node["type"] == 12)
                    .unwrap();
                gallery["items"][0]["media"]
                    .as_object_mut()
                    .unwrap()
                    .remove("attachment_id");
                Reply::json(response)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(
            client
                .send_image(&destination(), &Image::from_bytes(png()).unwrap(), None)
                .is_err()
        );
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|request| request.method == "POST")
                .count(),
            1
        );
    }

    #[test]
    fn keyboard_cleanup_preserves_native_text_and_media_without_legacy_fallback() {
        let mut question = menu();
        question["attachments"] = json!([attachment("501", "image/png", png().len())]);
        question["components"][0]["components"]
            .as_array_mut()
            .unwrap()
            .insert(
                1,
                json!({"type": 12, "items": [{"media": {"url": "attachment://private-file"}}]}),
            );
        let original = question.clone();
        let server =
            Server::new(
                move |request| match (request.method.as_str(), request.path.as_str()) {
                    ("GET", "/channels/300/messages/400") => Reply::json(question.clone()),
                    ("PATCH", "/channels/300/messages/400") => {
                        let sent = request.json();
                        assert_ne!(sent["flags"].as_u64().unwrap() & components::FLAG, 0);
                        assert!(sent.get("content").is_none());
                        question["components"] = sent["components"].clone();
                        question["flags"] = sent["flags"].clone();
                        Reply::json(question.clone())
                    }
                    _ => ordinary_reply(request),
                },
            );
        let mut client = server.connect();
        client.clear_keyboard(&destination(), "400").unwrap();
        let requests = server.requests();
        let sent = requests
            .iter()
            .find(|r| r.method == "PATCH")
            .unwrap()
            .json();
        assert_eq!(
            components::text_content(&sent),
            components::text_content(&original)
        );
        assert!(!has_any_controls(&sent));
        assert_eq!(
            sent["components"][0]["components"][1],
            original["components"][0]["components"][1]
        );
    }

    #[test]
    fn native_output_rejects_malformed_trees_without_losing_text_or_injecting_controls() {
        let server = Server::new(ordinary_reply);
        let client = server.connect();
        let text = "a".repeat(4000);
        let panel = components::message(vec![components::text(text.clone())]);
        assert_eq!(
            components::text_content(&client.payload(&panel, false).unwrap()).unwrap(),
            text
        );
        let mut oversized = panel.payload.clone();
        oversized["components"]
            .as_array_mut()
            .unwrap()
            .push(components::text("b"));
        assert!(
            client
                .payload(&Rendered { payload: oversized }, false)
                .is_err()
        );
        let many = components::message((0..40).map(|_| components::text("a")).collect());
        assert!(client.payload(&many, false).is_ok());
        let mut too_many = many.payload;
        too_many["components"]
            .as_array_mut()
            .unwrap()
            .push(components::text("a"));
        assert!(
            client
                .payload(&Rendered { payload: too_many }, false)
                .is_err()
        );
        let nested = components::message(vec![components::container(
            vec![components::container(
                vec![components::text("must not disappear")],
                None,
            )],
            None,
        )]);
        assert!(client.payload(&nested, false).is_err());
        let mut controls = components::message(vec![components::text("Question")]);
        controls.payload["reply_markup"] = json!({"inline_keyboard": [[
            {"text": "Answer", "callback_data": "q:nonce:0:pick-0:0"}
        ]]});
        assert!(client.payload(&controls, false).is_err());
        let allowed = client.payload(&controls, true).unwrap();
        assert!(has_control(
            &allowed,
            "q:nonce:0:pick-0:0",
            "q:nonce:0:pick-0:0"
        ));
        assert_eq!(
            components::text_content(&allowed).as_deref(),
            Some("Question")
        );
    }

    #[test]
    fn private_view_navigation_reuses_origin_receipt_even_at_capacity() {
        let mut saved = view_receipt();
        let server = Server::new(move |request| {
            if request.method == "GET" && request.path == "/channels/200/messages/400" {
                let mut receipt = message("400", "200", "123", "");
                let panel = dashboard_panel(components::DASHBOARD_MARKER);
                receipt["components"] = panel.payload["components"].clone();
                receipt["flags"] = panel.payload["flags"].clone();
                return Reply::json(receipt);
            }
            if request.path == "/webhooks/123/private-interaction-token"
                || request.path == "/webhooks/123/private-interaction-token/messages/800"
            {
                if matches!(request.method.as_str(), "POST" | "PATCH") {
                    let payload = request.json();
                    saved["components"] = payload["components"].clone();
                    saved["flags"] = payload["flags"].clone();
                }
                return Reply::json(saved.clone());
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        let mut source = message("400", "200", "123", "");
        source["components"] =
            dashboard_panel(components::DASHBOARD_MARKER).payload["components"].clone();
        source["flags"] = json!(components::FLAG);
        assert!(
            client
                .decode(&dashboard_event(source.clone()), &root(), false)
                .unwrap()
                .is_some()
        );
        client
            .answer_view("700", &dashboard_panel(components::VIEW_MARKER))
            .unwrap();
        let mut next = dashboard_event(view_receipt());
        next["d"]["id"] = json!("701");
        next["d"]["token"] = json!("next-interaction-token");
        assert!(client.decode(&next, &root(), false).unwrap().is_some());
        assert!(client.is_private_view("701"));
        let requests = server.requests();
        assert_eq!(requests.iter().filter(|r| r.method == "POST").count(), 1);
        for index in 1..MAX_CALLBACKS {
            client.views.insert(
                (1000 + index).to_string(),
                PrivateView {
                    token: "unused-origin".into(),
                    expires: Instant::now() + MEMORY_LIFETIME,
                    receipt: view_receipt(),
                },
            );
        }
        let mut filtered = dashboard_panel(components::VIEW_MARKER);
        filtered.payload["components"][0]["components"][0]["content"] =
            json!("## Ready agents\nOnly the ready conversations.");
        client.answer_view("701", &filtered).unwrap();
        let updated = client.source_message(&root(), "800").unwrap();
        assert_eq!(
            components::text_content(&updated),
            components::text_content(&filtered.payload)
        );
        assert_eq!(client.views.len(), MAX_CALLBACKS);
        let requests = server.requests();
        assert!(requests.iter().any(|r| r.method == "PATCH"
            && r.path == "/webhooks/123/private-interaction-token/messages/800"));
        assert!(
            requests
                .iter()
                .all(|r| r.method != "POST"
                    && !r.path.contains("next-interaction-token/messages/800"))
        );
        let mut fresh = dashboard_event(source);
        fresh["d"]["id"] = json!("702");
        assert!(client.decode(&fresh, &root(), false).unwrap().is_some());
        assert!(client.answer_view("702", &filtered).is_err());
        assert!(server.requests().iter().all(|r| r.method == "GET"));
        for view in client.views.values_mut() {
            view.expires = Instant::now() - Duration::from_secs(1);
        }
        client.expire_memory();
        assert!(client.views.is_empty());
    }

    #[test]
    fn uncertain_private_view_edit_retires_its_controls_without_replay() {
        let server = Server::new(|request| {
            if request.path == "/webhooks/123/private-interaction-token/messages/800" {
                return Reply {
                    disconnect: request.method == "PATCH",
                    ..Reply::json(view_receipt())
                };
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        client.views.insert(
            "800".into(),
            PrivateView {
                token: "private-interaction-token".into(),
                expires: Instant::now() + MEMORY_LIFETIME,
                receipt: view_receipt(),
            },
        );
        let event = dashboard_event(view_receipt());
        assert!(client.decode(&event, &root(), false).unwrap().is_some());
        assert!(
            client
                .answer_view("700", &dashboard_panel(components::VIEW_MARKER))
                .is_err()
        );
        assert!(!client.views.contains_key("800"));
        assert!(client.decode(&event, &root(), false).unwrap().is_none());
        let requests = server.requests();
        assert_eq!(requests.iter().filter(|r| r.method == "PATCH").count(), 1);
        assert!(requests.iter().all(|r| r.method != "POST"));
    }
}
