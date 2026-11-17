use super::{
    Callback, Destination, DiscordSettings, Format, HistoryCursor, Incoming, RemotePhoto,
    RemoteVoice, RenameOutcome, Rendered, ReplyPhoto, ReplyText, StatusCreateOutcome, Transport,
};
use super::{discord_components as components, presentation};
use anyhow::{Result, anyhow, bail, ensure};
use vendetta_media::{Image, MAX_IMAGE_BYTES};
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
    thread,
    time::{Duration, Instant},
};

mod channels;
#[path = "discord_gateway.rs"]
mod gateway;
mod inbound;
mod payload;
#[path = "discord_rendering.rs"]
mod rendering;
mod status;

pub(crate) use inbound::callback_data;
use inbound::gallery_attachment;
use payload::{
    ControlKind, component_nodes, has_any_controls, has_control, native_payload, prepare_edit,
    question_controls,
};
use status::{canonical_status, status_marker};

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
pub(crate) struct RejectedScope(&'static str);

impl std::fmt::Display for RejectedScope {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for RejectedScope {}

#[derive(Debug)]
pub(crate) struct RateLimited(pub(crate) Duration);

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
        let config = vendetta_http::strict(HTTP_TIMEOUT).https_only(true).build();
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
        self.ownership_topic = format!("vendetta:{}", self.account);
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
                    .header("User-Agent", "Vendetta (Discord messaging, 0.1)")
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
                    .header("User-Agent", "Vendetta (Discord messaging, 0.1)")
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

    fn create_status(
        &mut self,
        destination: &Destination,
        message: &Rendered,
    ) -> Result<StatusCreateOutcome> {
        self.post_status(destination, message)
    }

    fn reconcile_status(
        &mut self,
        destination: &Destination,
        message_id: &str,
        message: &Rendered,
    ) -> Result<bool> {
        self.reconcile_card(destination, message_id, message)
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
        self.poll_events(offset, destinations, history)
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
        self.create_category(project)
    }

    fn create(&mut self, name: &str, group: Option<&str>) -> Result<Destination> {
        self.create_channel(name, group)
    }

    fn rename(&mut self, destination: &Destination, name: &str) -> Result<RenameOutcome> {
        self.rename_channel(destination, name)
    }

    fn confirm_rename(&mut self, destination: &Destination, name: &str) -> Result<bool> {
        self.channel_renamed(destination, name)
    }

    fn delete_topic(&mut self, destination: &Destination) -> Result<()> {
        self.delete_channel(destination)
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
                "This voice message is over 32 MiB, more than Vendetta transcribes; send it in shorter parts".into(),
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
        let boundary = format!("vendetta-image-{:016x}", RandomState::new().hash_one(0_u8));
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
        self.is_live_view(callback_id)
    }

    fn answer_view(&mut self, id: &str, message: &Rendered) -> Result<()> {
        self.show_view(id, message)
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

fn valid_content(value: &str) -> bool {
    !value.contains('\0') && value.encode_utf16().take(MAX_CONTENT + 1).count() <= MAX_CONTENT
}

#[cfg(test)]
mod tests;
