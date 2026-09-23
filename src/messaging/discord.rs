use super::{
    Callback, Destination, DiscordSettings, Format, Incoming, RemotePhoto, RemoteVoice, Rendered,
    ReplyPhoto, Transport,
};
use crate::media::{Image, MAX_IMAGE_BYTES};
use crate::transcription::{Audio, MAX_AUDIO_BYTES, MAX_AUDIO_SECONDS};
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque, hash_map::RandomState},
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
const MAX_CONTENT: usize = 2000;
const MAX_RETRY_AFTER: Duration = Duration::from_secs(3);

#[derive(Debug)]
struct RateLimited(Duration);

impl std::fmt::Display for RateLimited {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Discord rate limited; bounded retry unavailable")
    }
}

impl std::error::Error for RateLimited {}

struct FileReference {
    url: String,
    unique_id: String,
    size: u64,
    mime: String,
    duration: Option<u32>,
    expires: Instant,
}

struct Interaction {
    token: String,
    destination: Destination,
    message_id: String,
    expires: Instant,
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
    owner: String,
    guild: String,
    channel: String,
    stop: Arc<AtomicBool>,
    gateway: Option<gateway::Gateway>,
    raw: VecDeque<Value>,
    pending: VecDeque<Incoming>,
    next_sequence: i64,
    files: HashMap<String, FileReference>,
    interactions: HashMap<String, Interaction>,
    nonce: u64,
    next_file: u64,
    #[cfg(test)]
    endpoint: Option<String>,
    #[cfg(test)]
    request_timeout: Duration,
}

impl Discord {
    pub(crate) fn connect(settings: &DiscordSettings, stop: Arc<AtomicBool>) -> Result<Self> {
        check_stop(&stop)?;
        let token = match (&settings.token_env, &settings.pass_item) {
            (Some(name), None) => {
                ensure!(
                    !name.is_empty()
                        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                    "Invalid Discord credential environment variable"
                );
                std::env::var(name).map_err(|_| {
                    anyhow!("Discord credential environment variable is unavailable")
                })?
            }
            (None, Some(item)) => super::telegram::load_pass(item, &stop)?,
            _ => bail!("Configure exactly one Discord credential source"),
        };
        let mut client = Self::new(settings, token.trim().to_owned(), stop)?;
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
        )?);
        Ok(client)
    }

    fn new(settings: &DiscordSettings, token: String, stop: Arc<AtomicBool>) -> Result<Self> {
        ensure!(
            snowflake(&settings.owner_id)
                && snowflake(&settings.guild_id)
                && snowflake(&settings.channel_id),
            "Discord owner, guild, and channel IDs must be canonical positive numeric IDs"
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
            owner: settings.owner_id.clone(),
            guild: settings.guild_id.clone(),
            channel: settings.channel_id.clone(),
            stop,
            gateway: None,
            raw: VecDeque::new(),
            pending: VecDeque::new(),
            next_sequence: 0,
            files: HashMap::new(),
            interactions: HashMap::new(),
            nonce: RandomState::new().hash_one(0_u8),
            next_file: 0,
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
            "{}:{}:{}:{}",
            self.bot, self.owner, self.guild, self.channel
        );
        self.pin_parent()?;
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
        let deadline = Instant::now() + self.timeout();
        let url = format!("{}{path}", self.endpoint());
        let authorization = format!("Bot {}", self.token);
        let mut retried = false;
        loop {
            check_stop(&self.stop)?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            ensure!(!remaining.is_zero(), "Discord operation deadline exceeded");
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
                    matches!(method, "POST" | "PATCH"),
                    "Invalid Discord HTTP method"
                );
                let request = if method == "POST" {
                    self.agent.post(&url)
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
            if let Some(result) = self.response_with_retry(response, &mut retried, deadline)? {
                return Ok(result);
            }
        }
    }

    fn response_with_retry(
        &self,
        response: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
        retried: &mut bool,
        deadline: Instant,
    ) -> Result<Option<Value>> {
        match self.response(response) {
            Ok(value) => Ok(Some(value)),
            Err(error) => {
                let Some(RateLimited(delay)) = error.downcast_ref::<RateLimited>() else {
                    return Err(error);
                };
                ensure!(
                    !*retried && *delay <= MAX_RETRY_AFTER && Instant::now() + *delay < deadline,
                    "Discord rate limit exceeds bounded retry window; not retried"
                );
                let until = Instant::now() + *delay;
                while Instant::now() < until {
                    check_stop(&self.stop)?;
                    thread::sleep(
                        until
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_millis(25)),
                    );
                }
                *retried = true;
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
            let envelope: Value = response
                .body_mut()
                .with_config()
                .limit(MAX_RESPONSE)
                .read_json()
                .map_err(|_| anyhow!("Discord malformed rate limit response; not retried"))?;
            let mut delay = envelope["retry_after"]
                .as_f64()
                .and_then(retry_duration)
                .ok_or_else(|| anyhow!("Discord invalid rate limit delay; not retried"))?;
            ensure!(
                envelope["global"].is_boolean(),
                "Discord invalid rate limit response; not retried"
            );
            if let Some(header_delay) = header_delay {
                delay = delay
                    .max(header_delay.ok_or_else(|| {
                        anyhow!("Discord invalid rate limit header; not retried")
                    })?);
            }
            return Err(RateLimited(delay).into());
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

    fn pin_parent(&self) -> Result<()> {
        let parent = self.request("GET", &format!("/channels/{}", self.channel), None, true)?;
        ensure!(
            parent["id"] == self.channel && parent["guild_id"] == self.guild && parent["type"] == 0,
            "Discord configured channel is not the exact guild text channel"
        );
        Ok(())
    }

    fn check_thread(&self, metadata: &Value, id: &str) -> Result<()> {
        ensure!(
            snowflake(id)
                && metadata["id"] == id
                && metadata["guild_id"] == self.guild
                && metadata["parent_id"] == self.channel
                && metadata["type"] == 11
                && metadata["owner_id"] == self.bot
                && metadata["thread_metadata"]["archived"].is_boolean()
                && metadata["thread_metadata"]["locked"].is_boolean(),
            "Discord thread is not an exact bot-owned thread under the configured channel"
        );
        Ok(())
    }

    fn pin(
        &self,
        destination: &Destination,
        require_thread: bool,
        writable: bool,
    ) -> Result<String> {
        ensure!(
            destination.channel == self.channel,
            "Discord destination is outside the configured channel"
        );
        ensure!(
            !require_thread || destination.thread.is_some(),
            "Discord topic operation requires a thread"
        );
        if let Some(id) = &destination.thread {
            ensure!(
                snowflake(id) && id != &self.channel,
                "Invalid Discord thread ID"
            );
        }
        self.pin_parent()?;
        let Some(id) = &destination.thread else {
            return Ok(self.channel.clone());
        };
        let metadata = self.request("GET", &format!("/channels/{id}"), None, true)?;
        self.check_thread(&metadata, id)?;
        if writable {
            ensure!(
                metadata["thread_metadata"]["locked"] == false,
                "Discord thread is locked; refusing to unlock it"
            );
            if metadata["thread_metadata"]["archived"] == true {
                let updated = self.request(
                    "PATCH",
                    &format!("/channels/{id}"),
                    Some(&json!({"archived": false})),
                    true,
                )?;
                self.check_thread(&updated, id)?;
                ensure!(
                    updated["thread_metadata"]["archived"] == false
                        && updated["thread_metadata"]["locked"] == false,
                    "Discord thread resume unconfirmed; not retried"
                );
            }
        }
        Ok(id.clone())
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
            .ok_or_else(|| anyhow!("Discord invalid message receipt; outcome may be uncertain"))?;
        ensure!(
            expected.is_none_or(|expected| id == expected)
                && message["channel_id"] == channel
                && message
                    .get("guild_id")
                    .is_none_or(|guild| guild == &self.guild)
                && message["author"]["id"] == self.bot
                && message["author"]["bot"] == true
                && message.get("webhook_id").is_none(),
            "Discord message is not an exact bot-authored receipt; outcome may be uncertain"
        );
        Ok(id.to_owned())
    }

    fn pin_message(&self, channel: &str, id: &str) -> Result<Value> {
        ensure!(snowflake(id), "Invalid Discord message ID");
        let message = self.request(
            "GET",
            &format!("/channels/{channel}/messages/{id}"),
            None,
            true,
        )?;
        self.check_message(&message, channel, Some(id))?;
        Ok(message)
    }

    fn payload(&self, message: &Rendered, buttons: bool) -> Result<Value> {
        let content = message.payload["content"]
            .as_str()
            .filter(|text| valid_content(text) && !text.is_empty())
            .ok_or_else(|| anyhow!("Invalid or oversized rendered Discord content"))?;
        let mut payload =
            json!({"content": content, "allowed_mentions": {"parse": []}, "flags": 4});
        if let Some(markup) = message.payload.get("reply_markup") {
            ensure!(buttons, "Discord progress cannot contain question controls");
            payload["components"] = rendering::components(markup)?;
        }
        // Never copy channel IDs, references, files, mentions, or arbitrary components from payloads.
        Ok(payload)
    }

    fn expire_memory(&mut self) {
        let now = Instant::now();
        self.files.retain(|_, file| file.expires > now);
        self.interactions
            .retain(|_, interaction| interaction.expires > now);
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
            MAX_AUDIO_BYTES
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
            let duration = attachment["duration_secs"].as_f64().filter(|duration| {
                duration.is_finite() && *duration > 0.0 && *duration <= f64::from(MAX_AUDIO_SECONDS)
            })?;
            Some(duration.ceil() as u32)
        } else {
            if !image_mime(mime) || attachment.get("duration_secs").is_some() {
                return None;
            }
            None
        };
        if self.files.len() >= MAX_FILES {
            return None;
        }
        let unique_id = format!("{channel}:{attachment_id}");
        self.next_file = self.next_file.checked_add(1)?;
        let id = format!("d{:016x}:{}", self.nonce, self.next_file);
        self.files.insert(
            id.clone(),
            FileReference {
                url: url.to_owned(),
                unique_id: unique_id.clone(),
                size,
                mime: mime.to_owned(),
                duration,
                expires: Instant::now() + MEMORY_LIFETIME,
            },
        );
        Some((id, unique_id, size, duration))
    }

    fn content(&mut self, message: &Value, channel: &str, bot: bool) -> Option<Content> {
        if !matches!(message["type"].as_u64(), Some(0 | 19))
            || message.get("webhook_id").is_some()
            || message.get("message_snapshots").is_some()
            || message.get("poll").is_some()
            || message["sticker_items"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
            || message
                .get("edited_timestamp")
                .is_some_and(|value| !value.is_null())
        {
            return None;
        }
        let content = message["content"].as_str().filter(|text| {
            !text.contains('\0') && text.encode_utf16().take(4001).count() <= 4000
        })?;
        let attachments = message["attachments"].as_array()?;
        let flags = message.get("flags").map_or(Some(0), Value::as_u64)?;
        if flags & ((1 << 14) | (1 << 15)) != 0 {
            return None;
        }
        let voice = flags & 8192 != 0;
        if attachments.is_empty() && !voice && !content.is_empty() {
            return Some(Content {
                text: Some(content.to_owned()),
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
                text: (!content.is_empty()).then(|| content.to_owned()),
                photo: Some(RemotePhoto {
                    id,
                    unique_id,
                    size: Some(size),
                }),
                voice: None,
            })
        }
    }

    fn decode(&mut self, event: &Value) -> Result<Option<Incoming>> {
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
        let destination = Destination {
            channel: self.channel.clone(),
            thread: (channel != self.channel).then(|| channel.to_owned()),
        };
        // Channel metadata is authoritative; gateway-supplied parent IDs are never trusted.
        if self.pin(&destination, false, false).is_err() {
            return Ok(None);
        }
        let mut incoming = Incoming {
            sequence: 0,
            destination: destination.clone(),
            authorized: true,
            text: None,
            reply_to: None,
            photo: None,
            voice: None,
            reply_voice: None,
            reply_photo: None,
            callback: None,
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
            if self
                .check_message(&data["message"], channel, Some(message_id))
                .is_err()
            {
                return Ok(None);
            }
            let custom_id = data["data"]["custom_id"].as_str().unwrap_or_default();
            let selected = if custom_id == rendering::SELECT_ID
                && data["data"]["component_type"] == 3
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
            let message = match self.pin_message(channel, message_id) {
                Ok(message) => message,
                Err(_) => return Ok(None),
            };
            if !has_control(&message, custom_id, selected) {
                return Ok(None);
            }
            self.interactions.insert(
                id.to_owned(),
                Interaction {
                    token: token.to_owned(),
                    destination,
                    message_id: message_id.to_owned(),
                    expires: Instant::now() + MEMORY_LIFETIME,
                },
            );
            incoming.callback = Some(Callback {
                id: id.to_owned(),
                data: selected.to_owned(),
                message_id: message_id.to_owned(),
            });
        } else {
            if !data["id"].as_str().is_some_and(snowflake) {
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
                // Missing/deleted references must never turn into contextless input.
                let reply = &data["referenced_message"];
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
                }
                // Other text-only replies follow Telegram's ordinary-input behavior.
            } else if data.get("referenced_message").is_some() {
                return Ok(None);
            }
            incoming.text = content.text;
            incoming.photo = content.photo;
            incoming.voice = content.voice;
        }
        Ok(Some(incoming))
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
            file.unique_id == unique_id && size == Some(file.size) && duration == file.duration,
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
            .map(str::trim);
        ensure!(
            mime == Some(file.mime.as_str()),
            "Discord attachment content type does not match verified metadata"
        );
        if let Some(length) = response.headers().get("content-length") {
            ensure!(
                length
                    .to_str()
                    .ok()
                    .and_then(|value| value.parse::<u64>().ok())
                    == Some(file.size),
                "Discord attachment download size does not match verified metadata"
            );
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(limit as u64 + 1)
            .read_to_vec()
            .map_err(|_| anyhow!("Discord attachment download invalid or oversized response"))?;
        check_stop(&self.stop)?;
        ensure!(
            bytes.len() <= limit && bytes.len() as u64 == file.size,
            "Discord attachment download size does not match verified metadata"
        );
        Ok((bytes, file.mime.clone()))
    }
}

impl Transport for Discord {
    fn platform(&self) -> &str {
        "discord"
    }
    fn account(&self) -> &str {
        &self.account
    }
    fn owner(&self) -> &str {
        &self.owner
    }

    fn poll(&mut self, offset: Option<i64>) -> Result<Vec<Incoming>> {
        check_stop(&self.stop)?;
        self.expire_memory();
        let offset = offset.unwrap_or(0);
        ensure!(
            (0..i64::MAX).contains(&offset),
            "Invalid Discord local polling offset"
        );
        self.pending.retain(|incoming| incoming.sequence >= offset);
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
        if self.pending.is_empty()
            && self.raw.is_empty()
            && let Some(gateway) = &mut self.gateway
        {
            self.raw.extend(gateway.drain(MAX_POLL)?);
        }
        while self.pending.len() < MAX_POLL {
            let Some(event) = self.raw.pop_front() else {
                break;
            };
            if let Some(mut incoming) = self.decode(&event)? {
                incoming.sequence = self.next_sequence;
                self.next_sequence = self
                    .next_sequence
                    .checked_add(1)
                    .filter(|next| *next < i64::MAX)
                    .ok_or_else(|| anyhow!("Discord local update sequence exhausted"))?;
                self.pending.push_back(incoming);
            }
        }
        // Failed decoding must not retain signed URLs or exhaust the bounded media table.
        self.files.retain(|id, _| {
            self.pending
                .iter()
                .any(|incoming| file_ids(incoming).any(|file| file == id))
        });
        Ok(self.pending.iter().cloned().collect())
    }

    fn create(&mut self, name: &str) -> Result<Destination> {
        let name = thread_name(name)?;
        self.pin_parent()?;
        // Public threads inherit the configured parent channel's owner-only visibility.
        let created = self.request(
            "POST",
            &format!("/channels/{}/threads", self.channel),
            Some(&json!({"name": name, "type": 11, "auto_archive_duration": 1440})),
            true,
        )?;
        let id = created["id"]
            .as_str()
            .filter(|id| snowflake(id))
            .ok_or_else(|| anyhow!("Discord thread creation unconfirmed; not retried"))?;
        self.check_thread(&created, id)?;
        Ok(Destination {
            channel: self.channel.clone(),
            thread: Some(id.to_owned()),
        })
    }

    fn rename(&mut self, destination: &Destination, name: &str) -> Result<()> {
        let name = thread_name(name)?;
        let channel = self.pin(destination, true, true)?;
        let renamed = self.request(
            "PATCH",
            &format!("/channels/{channel}"),
            Some(&json!({"name": name})),
            true,
        )?;
        self.check_thread(&renamed, &channel)?;
        ensure!(
            renamed["name"] == name,
            "Discord thread rename unconfirmed; not retried"
        );
        Ok(())
    }

    fn delete_topic(&mut self, destination: &Destination) -> Result<()> {
        // The router calls this only after exact owner /delete and confirmed agent termination.
        let channel = self.pin(destination, true, false)?;
        let deleted = self.request("DELETE", &format!("/channels/{channel}"), None, true)?;
        self.check_thread(&deleted, &channel)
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
        let payload = self.payload(message, true)?;
        let channel = self.pin(destination, false, true)?;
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
        let payload = self.payload(message, false)?;
        let channel = self.pin(destination, false, true)?;
        self.pin_message(&channel, message_id)?;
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
        let channel = self.pin(destination, false, true)?;
        self.pin_message(&channel, message_id)?;
        let result = self.request(
            "PATCH",
            &format!("/channels/{channel}/messages/{message_id}"),
            Some(&json!({"components": [], "allowed_mentions": {"parse": []}, "flags": 4})),
            true,
        )?;
        self.check_message(&result, &channel, Some(message_id))?;
        ensure!(
            result["components"].as_array().is_some_and(Vec::is_empty),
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
        ensure!(
            voice.duration > 0 && voice.duration <= MAX_AUDIO_SECONDS,
            "Invalid Discord voice duration"
        );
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
        let channel = self.pin(destination, false, true)?;
        let content = caption.map(|caption| rendering::render(caption, Format::Plain));
        ensure!(
            content.as_ref().is_none_or(|parts| parts.len() <= 1),
            "Discord image caption exceeds rendered bounds"
        );
        let mut payload = json!({"allowed_mentions": {"parse": []}, "flags": 4,
            "attachments": [{"id": 0, "filename": format!("image.{}", image.extension())}]});
        if let Some(part) = content.as_ref().and_then(|parts| parts.first()) {
            payload["content"] = part.payload["content"].clone();
        }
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
        let mut retried = false;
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
                ensure!(
                    response["attachments"]
                        .as_array()
                        .is_some_and(|attachments| attachments.len() == 1
                            && attachments[0]["id"].as_str().is_some_and(snowflake)
                            && attachments[0]["size"].as_u64() == Some(image.bytes().len() as u64)),
                    "Discord image attachment receipt unconfirmed; not retried"
                );
                return Ok(());
            }
        }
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
        let channel = self.pin(&interaction.destination, false, false)?;
        self.pin_message(&channel, &interaction.message_id)?;
        let rendered = rendering::render(text, Format::Plain);
        ensure!(
            rendered.len() == 1,
            "Discord callback answer exceeds bounds"
        );
        let mut payload = self.payload(&rendered[0], false)?;
        payload["flags"] = json!(4 | 64);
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
                    .is_some_and(|flags| flags & 64 != 0),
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
    (seconds.is_finite() && (0.0..=3.0).contains(&seconds))
        .then(|| Duration::from_secs_f64(seconds))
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

fn callback_data(value: &str) -> bool {
    value.starts_with("q:")
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-'))
}

fn valid_content(value: &str) -> bool {
    !value.contains('\0') && value.encode_utf16().take(MAX_CONTENT + 1).count() <= MAX_CONTENT
}

fn thread_name(value: &str) -> Result<String> {
    ensure!(
        !value.trim().is_empty()
            && value.encode_utf16().count() <= 128
            && !value.chars().any(char::is_control),
        "Invalid Discord thread name"
    );
    // The shared router retains its 128-unit title; Discord has a 100-character surface.
    Ok(value.chars().take(100).collect())
}

fn question_prompt(value: &str) -> bool {
    value.starts_with(super::QUESTION_PREFIX)
        || value.starts_with(super::QUESTION_REPLY_PREFIX)
        || value.starts_with("Muxscope question\\:\n")
        || value.starts_with("Muxscope question reply\\:\n")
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

fn has_control(message: &Value, custom_id: &str, selected: &str) -> bool {
    message["components"].as_array().is_some_and(|rows| {
        rows.iter().any(|row| {
            row["type"] == 1
                && row["components"].as_array().is_some_and(|components| {
                    components.iter().any(|component| {
                        component["disabled"] != true
                            && component["custom_id"] == custom_id
                            && ((component["type"] == 2
                                && custom_id == selected
                                && callback_data(selected))
                                || (component["type"] == 3
                                    && custom_id == rendering::SELECT_ID
                                    && component["options"].as_array().is_some_and(|options| {
                                        options.iter().any(|option| option["value"] == selected)
                                    })))
                    })
                })
        })
    })
}

fn question_controls(message: &Value) -> bool {
    message["components"].as_array().is_some_and(|rows| {
        rows.iter().any(|row| {
            row["components"].as_array().is_some_and(|components| {
                components.iter().any(|component| {
                    component["custom_id"]
                        .as_str()
                        .is_some_and(|id| callback_data(id) || id == rendering::SELECT_ID)
                })
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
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
    }

    impl Server {
        fn new(mut handler: impl FnMut(&Request) -> Reply + Send + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
            let (sender, requests) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let stopping = stop.clone();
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
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    stream
                        .set_write_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let Some(request) = read_request(&mut stream) else {
                        continue;
                    };
                    let reply = handler(&request);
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
            channel_id: "200".into(),
            token_env: None,
            pass_item: None,
        }
    }

    fn parent() -> Value {
        json!({"id": "200", "guild_id": "100", "type": 0})
    }
    fn thread_metadata() -> Value {
        json!({"id": "300", "guild_id": "100", "parent_id": "200", "owner_id": "123", "type": 11,
            "name": "topic", "thread_metadata": {"archived": false, "locked": false}})
    }
    fn destination() -> Destination {
        Destination {
            channel: "200".into(),
            thread: Some("300".into()),
        }
    }
    fn root() -> Destination {
        Destination {
            channel: "200".into(),
            thread: None,
        }
    }
    fn message(id: &str, channel: &str, author: &str, content: &str) -> Value {
        json!({"id": id, "channel_id": channel, "guild_id": "100", "type": 0,
            "author": {"id": author, "bot": author == "123"}, "content": content, "attachments": [], "components": [], "flags": 0})
    }
    fn dispatch(message: Value) -> Value {
        json!({"t": "MESSAGE_CREATE", "s": 900, "d": message})
    }
    fn menu() -> Value {
        let mut message = message("400", "300", "123", "Muxscope question\\:\nChoose");
        message["components"] = json!([{"type": 1, "components": [
            {"type": 2, "style": 2, "custom_id": "q:nonce:0:pick-0:0", "label": "One"},
            {"type": 3, "custom_id": rendering::SELECT_ID, "options": [{"label": "Two", "value": "q:nonce:0:pick-0:1"}]}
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
            ("GET", "/channels/200") => Reply::json(parent()),
            ("GET", "/channels/300")
            | ("DELETE", "/channels/300")
            | ("POST", "/channels/200/threads") => Reply::json(thread_metadata()),
            ("PATCH", "/channels/300") => {
                let mut metadata = thread_metadata();
                if let Some(name) = request.json().get("name") {
                    metadata["name"] = name.clone();
                }
                Reply::json(metadata)
            }
            ("GET", "/channels/300/messages/400") => Reply::json(menu()),
            ("POST", "/channels/300/messages") | ("PATCH", "/channels/300/messages/400") => {
                let mut result = message("400", "300", "123", "sent");
                if let Some(content) = request.json().get("content") {
                    result["content"] = content.clone();
                }
                if let Some(components) = request.json().get("components") {
                    result["components"] = components.clone();
                }
                if request.headers.contains("multipart/form-data") {
                    result["attachments"] = json!([attachment("501", "image/png", png().len())]);
                }
                Reply::json(result)
            }
            ("POST", "/channels/200/messages") => Reply::json(message("400", "200", "123", "sent")),
            ("POST", "/webhooks/123/private-interaction-token") => {
                let mut result = message("800", "300", "123", "accepted");
                result["flags"] = json!(64);
                result["webhook_id"] = json!("123");
                Reply::json(result)
            }
            _ => Reply {
                status: 404,
                ..Reply::json(json!({"message": "not found"}))
            },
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
        assert_eq!(client.account(), "123:42:100:200");
        let target = client.create("topic").unwrap();
        assert_eq!(target, destination());
        client.rename(&target, &"a".repeat(128)).unwrap();
        let mut rendered = client
            .render("**Final** @everyone", Format::Markdown)
            .unwrap()
            .remove(0);
        rendered.payload["channel_id"] = json!("999");
        rendered.payload["message_reference"] = json!({"message_id": "999"});
        rendered.payload["allowed_mentions"] = json!({"parse": ["everyone"]});
        rendered.payload["components"] = json!([{"type": 2, "url": "https://evil.example"}]);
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
        let mutation = requests
            .iter()
            .find(|request| request.method == "POST" && request.path == "/channels/300/messages")
            .unwrap()
            .json();
        assert_eq!(mutation["allowed_mentions"], json!({"parse": []}));
        assert!(mutation.get("channel_id").is_none());
        assert!(mutation.get("message_reference").is_none());
        assert_eq!(
            mutation["components"][0]["components"][0]["custom_id"],
            "q:nonce:0:pick-0:0"
        );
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
    fn poll_assigns_local_offsets_and_preserves_pending_and_overflow() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        for index in 0..20 {
            client.push_event_for_test(dispatch(message(
                &(400 + index).to_string(),
                "200",
                "42",
                &index.to_string(),
            )));
        }
        let first = client.poll(Some(17)).unwrap();
        assert_eq!(
            first.iter().map(|item| item.sequence).collect::<Vec<_>>(),
            (17..33).collect::<Vec<_>>()
        );
        assert_eq!(client.poll(Some(17)).unwrap()[0].text.as_deref(), Some("0"));
        let next = client.poll(Some(33)).unwrap();
        assert_eq!(
            next.iter().map(|item| item.sequence).collect::<Vec<_>>(),
            vec![33, 34, 35, 36]
        );
        assert_eq!(next[0].text.as_deref(), Some("16"));
        assert!(client.poll(Some(37)).unwrap().is_empty());
        assert!(client.poll(Some(-1)).is_err());
    }

    #[test]
    fn incoming_rejects_other_owner_guild_webhook_dm_and_foreign_threads() {
        let server = Server::new(|request| {
            if request.path == "/channels/301" {
                let mut metadata = thread_metadata();
                metadata["id"] = json!("301");
                metadata["parent_id"] = json!("999");
                Reply::json(metadata)
            } else if request.path == "/channels/302" {
                let mut metadata = thread_metadata();
                metadata["id"] = json!("302");
                metadata["owner_id"] = json!("42");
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
        dm.as_object_mut().unwrap().remove("guild_id");
        let mut webhook = base.clone();
        webhook["webhook_id"] = json!("42");
        for event in [
            message("401", "300", "43", "outsider"),
            message("401", "300", "123", "bot"),
            message("401", "301", "42", "foreign-parent"),
            message("401", "302", "42", "foreign-owner"),
            message("401", "0300", "42", "noncanonical"),
            wrong_guild,
            dm,
            webhook,
            base,
        ] {
            client.push_event_for_test(dispatch(event));
        }
        let incoming = client.poll(None).unwrap();
        assert_eq!(incoming.len(), 1);
        assert_eq!(incoming[0].text.as_deref(), Some("owned"));
        assert_eq!(incoming[0].destination, destination());
    }

    #[test]
    fn metadata_revalidation_prevents_moved_thread_and_wrong_receipt_mutations() {
        let server = Server::new(|request| {
            if request.path == "/channels/300" {
                let mut metadata = thread_metadata();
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
    fn unlocked_autoarchive_resumes_before_send_but_locked_thread_never_mutates() {
        let server = Server::new(|request| {
            if request.method == "GET" && request.path == "/channels/300" {
                let mut metadata = thread_metadata();
                metadata["thread_metadata"]["archived"] = json!(true);
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        client
            .send(
                &destination(),
                &client.render("resume", Format::Plain).unwrap().remove(0),
            )
            .unwrap();
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations[0].path, "/channels/300");
        assert_eq!(mutations[0].json(), json!({"archived": false}));
        assert_eq!(mutations[1].path, "/channels/300/messages");

        let server = Server::new(|request| {
            if request.path == "/channels/300" {
                let mut metadata = thread_metadata();
                metadata["thread_metadata"] = json!({"archived": true, "locked": true});
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(
            client
                .send(
                    &destination(),
                    &client.render("no", Format::Plain).unwrap().remove(0)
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
        client.push_event_for_test(dispatch(reply_to(current, reference)));
        let mut reference = message("403", "300", "42", "");
        reference["flags"] = json!(8192);
        let mut audio = attachment("503", "audio/wav", wav().len());
        audio["duration_secs"] = json!(0.5);
        reference["attachments"] = json!([audio]);
        client.push_event_for_test(dispatch(reply_to(
            message("404", "300", "42", "about this"),
            reference.clone(),
        )));
        client.push_event_for_test(dispatch(reference));
        let incoming = client.poll(None).unwrap();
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
        for case in cases {
            client.push_event_for_test(dispatch(case));
        }
        assert!(client.poll(None).unwrap().is_empty());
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
        for url in bad_urls {
            let mut file = base.clone();
            file["url"] = json!(url);
            let mut current = message("402", "300", "42", "not contextless");
            current["attachments"] = json!([file]);
            client.push_event_for_test(dispatch(current));
        }
        let mut oversized = base.clone();
        oversized["size"] = json!(MAX_IMAGE_BYTES + 1);
        let mut current = message("402", "300", "42", "not contextless");
        current["attachments"] = json!([oversized]);
        client.push_event_for_test(dispatch(current));
        let mut voice = message("403", "300", "42", "");
        voice["flags"] = json!(8192);
        let mut file = attachment("501", "audio/ogg", 100);
        file["duration_secs"] = json!(MAX_AUDIO_SECONDS + 1);
        voice["attachments"] = json!([file]);
        client.push_event_for_test(dispatch(voice));
        assert!(client.poll(None).unwrap().is_empty());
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
                            delay: Duration::from_millis(300),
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
            client.push_event_for_test(dispatch(current));
            let incoming = client.poll(None).unwrap();
            let photo = incoming[0].photo.as_ref().unwrap();
            client.request_timeout = Duration::from_millis(75);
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
            client.push_event_for_test(event);
        }
        assert!(client.poll(None).unwrap().is_empty());
        let mut selected = interaction();
        selected["d"]["data"] = json!({"component_type": 3, "custom_id": rendering::SELECT_ID, "values": ["q:nonce:0:pick-0:1"]});
        client.push_event_for_test(selected);
        let incoming = client.poll(None).unwrap();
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
        assert_eq!(followup.json()["flags"], 68);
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
        assert_eq!(requests.last().unwrap().json()["components"], json!([]));
    }

    #[test]
    fn escaped_custom_question_prompt_retains_reply_identity() {
        let server = Server::new(ordinary_reply);
        let mut client = server.connect();
        let rendered = client
            .render("Which option?", Format::Question)
            .unwrap()
            .remove(0);
        let question = message(
            "400",
            "300",
            "123",
            rendered.payload["content"].as_str().unwrap(),
        );
        client.push_event_for_test(dispatch(reply_to(
            message("401", "300", "42", "my answer"),
            question,
        )));
        let incoming = client.poll(None).unwrap();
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
            client.push_event_for_test(interaction());
            assert_eq!(client.poll(None).unwrap().len(), 1);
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
        client.request_timeout = Duration::from_millis(75);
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
        client.push_event_for_test(dispatch(current));
        let incoming = client.poll(None).unwrap();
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
        client.push_event_for_test(dispatch(current));
        let first = client.poll(Some(17)).unwrap();
        let id = first[0].photo.as_ref().unwrap().id.clone();
        assert_eq!(
            client.poll(Some(17)).unwrap()[0].photo.as_ref().unwrap().id,
            id
        );
        assert!(client.files.contains_key(&id));
        assert!(client.poll(Some(18)).unwrap().is_empty());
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
            },
            Destination {
                channel: "200".into(),
                thread: Some("0300".into()),
            },
        ] {
            assert!(client.send(&target, &rendered).is_err());
        }
        assert!(client.delete_topic(&root()).is_err());
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }
}
