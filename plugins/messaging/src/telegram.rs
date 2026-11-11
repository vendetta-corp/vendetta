use super::{
    Callback, Destination, Format, Incoming, InputOutcome, MAX_DOCUMENT_BYTES, RemoteDocument,
    RemotePhoto, RemoteVoice, RenameOutcome, Rendered, ReplyDocument, ReplyPhoto, ReplyText,
    TelegramSettings, Transport, inbox::Inbox,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use muxscope_media::{Image, MAX_IMAGE_BYTES};
use muxscope_transcription::{Audio, MAX_AUDIO_BYTES};

/// Telegram will not serve a file this large to a bot.
#[derive(Debug)]
struct FileTooBig;

impl std::fmt::Display for FileTooBig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Telegram file is too big to download")
    }
}

impl std::error::Error for FileTooBig {}

/// The most the Bot API's getFile serves; a larger voice note is told, never fetched.
const MAX_VOICE_DOWNLOAD: usize = 20 * 1024 * 1024;
/// Telegram's own upload ceiling: a voice note's reported size within it is kept.
const MAX_VOICE_REFERENCE: usize = 2 * 1024 * 1024 * 1024;
use serde_json::{Value, json};
use std::{
    collections::{HashSet, hash_map::RandomState},
    hash::BuildHasher,
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[path = "rendering.rs"]
mod rendering;

const HTTP_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_RESPONSE: u64 = 2 * 1024 * 1024;
const STOP_INTERVAL: Duration = Duration::from_millis(25);
const MAX_RETRY_AFTER: u64 = 3;
const MAX_FILE_ID: usize = 512;
const MAX_CALLBACK_ID: usize = 256;

enum RequestBody<'a> {
    Json(&'a Value),
    Multipart {
        prefix: &'a str,
        image: &'a [u8],
        suffix: &'a str,
        content_type: &'a str,
    },
}

#[derive(Debug)]
struct MessageNotModified;

impl std::fmt::Display for MessageNotModified {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Telegram message is not modified")
    }
}

impl std::error::Error for MessageNotModified {}

// Deliberately not Debug: the API URL necessarily embeds the credential.
pub(crate) struct Telegram {
    agent: ureq::Agent,
    token: String,
    account: String,
    owner: String,
    username: Option<String>,
    owner_id: i64,
    stop: Arc<AtomicBool>,
    inbox: Option<Arc<Inbox>>,
    /// A long poll left running when core events cut the wait short. Telegram
    /// confirms updates only by a later offset, so its reply stays valid for
    /// the same offset and is never re-requested concurrently.
    inflight: Option<(Option<i64>, mpsc::Receiver<Result<Value>>)>,
    /// The topics of muted agents, whose messages arrive without a sound.
    muted: HashSet<String>,
    /// What is sent now belongs to a quiet turn.
    quiet: bool,
    #[cfg(test)]
    endpoint: Option<String>,
    #[cfg(test)]
    request_timeout: Duration,
}

impl Telegram {
    pub(crate) fn connect(settings: &TelegramSettings, stop: Arc<AtomicBool>) -> Result<Self> {
        check_stop(&stop)?;
        ensure!(
            settings.owner_id > 0,
            "Telegram owner must be a positive numeric user ID"
        );
        let token = settings.token.load(&stop)?;
        let mut client = Self::new(token, settings.owner_id, stop)?;
        client.verify_identity()?;
        Ok(client)
    }

    fn new(token: String, owner_id: i64, stop: Arc<AtomicBool>) -> Result<Self> {
        ensure!(
            owner_id > 0,
            "Telegram owner must be a positive numeric user ID"
        );
        let account = token_account(&token)?;
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .https_only(true)
            .max_redirects(0)
            .timeout_global(Some(HTTP_TIMEOUT))
            .max_response_header_size(16 * 1024)
            // No pooled connection replay: mutations are never retried after an
            // uncertain write. The explicit 429 branch below is the sole retry.
            .max_idle_connections(0)
            .build();
        Ok(Self {
            agent: ureq::Agent::new_with_config(config),
            token,
            account,
            owner: owner_id.to_string(),
            owner_id,
            username: None,
            stop,
            inbox: None,
            inflight: None,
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
        settings: &TelegramSettings,
        stop: Arc<AtomicBool>,
        api_base: &str,
        token: &str,
    ) -> Result<Self> {
        let address = api_base
            .strip_prefix("http://")
            .and_then(|address| address.parse::<std::net::SocketAddr>().ok())
            .filter(|address| address.ip().is_loopback())
            .ok_or_else(|| anyhow!("Telegram test endpoint must be a loopback address"))?;
        let mut client = Self::new(token.to_owned(), settings.owner_id, stop)?;
        client.endpoint = Some(format!("http://{address}"));
        client.verify_identity()?;
        Ok(client)
    }

    fn verify_identity(&mut self) -> Result<()> {
        let identity = self.request("getMe", &json!({}))?;
        ensure!(
            identity["is_bot"] == true
                && identity["id"].as_i64().map(|id| id.to_string()).as_ref() == Some(&self.account),
            "Telegram credential does not match bot identity"
        );
        ensure!(
            identity["has_topics_enabled"] == true,
            "Enable private-chat topics for the Telegram bot before starting messaging"
        );
        self.username = identity["username"]
            .as_str()
            .filter(|name| {
                !name.is_empty()
                    && name.len() <= 32
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            })
            .map(str::to_owned);
        Ok(())
    }

    fn deadline(&self) -> Instant {
        #[cfg(test)]
        let timeout = self.request_timeout;
        #[cfg(not(test))]
        let timeout = HTTP_TIMEOUT;
        Instant::now() + timeout
    }

    fn download_deadline(&self) -> Instant {
        #[cfg(test)]
        let timeout = self.request_timeout;
        // Covers `getFile` and the transfer: a phone upload can still be settling.
        #[cfg(not(test))]
        let timeout = Duration::from_secs(60);
        Instant::now() + timeout
    }

    fn endpoint(&self) -> &str {
        #[cfg(test)]
        if let Some(endpoint) = &self.endpoint {
            return endpoint;
        }
        "https://api.telegram.org"
    }

    fn request(&self, method: &'static str, payload: &Value) -> Result<Value> {
        self.request_body(method, RequestBody::Json(payload), self.deadline())
    }

    fn request_body(
        &self,
        method: &'static str,
        body: RequestBody<'_>,
        deadline: Instant,
    ) -> Result<Value> {
        self.request_body_with_retry(method, body, deadline, true)
    }

    fn request_body_with_retry(
        &self,
        method: &'static str,
        body: RequestBody<'_>,
        deadline: Instant,
        allow_retry: bool,
    ) -> Result<Value> {
        let mut retried = false;
        let url = format!("{}/bot{}/{method}", self.endpoint(), self.token);
        loop {
            check_stop(&self.stop)?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            ensure!(!remaining.is_zero(), "Telegram operation deadline exceeded");
            let request = self
                .agent
                .post(&url)
                .config()
                .timeout_global(Some(remaining));
            #[cfg(test)]
            let request = if self.endpoint.is_some() {
                request.https_only(false).proxy(None)
            } else {
                request
            };
            let request = request.build();
            let response = match &body {
                RequestBody::Json(payload) => request.send_json(payload),
                RequestBody::Multipart {
                    prefix,
                    image,
                    suffix,
                    content_type,
                } => {
                    // Rebuild the borrowed reader only after an explicit 429.
                    // The image itself is never cloned or encoded as text.
                    let mut reader = prefix.as_bytes().chain(*image).chain(suffix.as_bytes());
                    request
                        .header("Content-Type", *content_type)
                        .header(
                            "Content-Length",
                            (prefix.len() + image.len() + suffix.len()).to_string(),
                        )
                        .send(ureq::SendBody::from_reader(&mut reader))
                }
            };
            let mut response = response
                // Never retain ureq errors: even their source chains can contain
                // credential URLs or fragments of untrusted response bodies.
                .map_err(|_| {
                    anyhow!("Telegram {method} transport failure; outcome may be uncertain")
                })?;
            let status = response.status().as_u16();
            let mut envelope: Value = response
                .body_mut()
                .with_config()
                .limit(MAX_RESPONSE)
                .read_json()
                .map_err(|_| {
                    anyhow!(
                        "Telegram {method} invalid or oversized response; outcome may be uncertain"
                    )
                })?;
            if (status == 429 || status == 200)
                && envelope["ok"] == false
                && envelope["error_code"] == 429
            {
                let requested = envelope["parameters"]["retry_after"].as_u64();
                // A rate limit is an explicit refusal: nothing was sent.
                let refused = || {
                    let retry_after = Duration::from_secs(requested.unwrap_or(1).clamp(1, 300));
                    anyhow::Error::new(super::Refused {
                        retry_after: Some(retry_after),
                    })
                    .context(format!("Telegram {method} rate limited; not retried"))
                };
                let delay = match requested {
                    Some(delay) if allow_retry && delay <= MAX_RETRY_AFTER && !retried => {
                        Duration::from_secs(delay)
                    }
                    _ => return Err(refused()),
                };
                if Instant::now() + delay >= deadline {
                    return Err(refused());
                }
                wait_until(Instant::now() + delay, &self.stop)?;
                retried = true;
                continue;
            }
            if matches!(method, "editMessageText" | "editMessageReplyMarkup")
                && (status == 400 || status == 200)
                && envelope["ok"] == false
                && envelope["error_code"] == 400
                && matches!(
                    envelope["description"].as_str(),
                    Some("Bad Request: message is not modified")
                        | Some(
                            "Bad Request: message is not modified: specified new message content and reply markup are exactly the same as a current content and reply markup of the message"
                        )
                )
            {
                return Err(MessageNotModified.into());
            }
            if method == "getFile"
                && status == 400
                && envelope["ok"] == false
                && envelope["description"]
                    .as_str()
                    .is_some_and(|description| description.contains("file is too big"))
            {
                return Err(FileTooBig.into());
            }
            if (400..500).contains(&status)
                && envelope["ok"] == false
                && envelope["error_code"].as_u64() == Some(u64::from(status))
            {
                let description: String = envelope["description"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| c.is_ascii_graphic() || *c == ' ')
                    .take(120)
                    .collect();
                return Err(
                    anyhow::Error::new(super::Refused { retry_after: None }).context(format!(
                        "Telegram {method} refused ({status}): {description}"
                    )),
                );
            }
            ensure!(
                (200..300).contains(&status),
                "Telegram {method} HTTP failure ({status}); outcome may be uncertain"
            );
            ensure!(
                envelope["ok"] == true,
                "Telegram {method} rejected the request"
            );
            let result = envelope
                .get_mut("result")
                .map(Value::take)
                .filter(|result| !result.is_null())
                .ok_or_else(|| {
                    anyhow!("Telegram {method} invalid success response; outcome may be uncertain")
                })?;
            return Ok(result);
        }
    }

    fn destination(&self, destination: &Destination, require_thread: bool) -> Result<Value> {
        ensure!(
            destination.channel == self.owner && destination.group.is_none(),
            "Telegram destination is not the configured owner"
        );
        let mut payload = json!({"chat_id": self.owner_id});
        if let Some(thread) = &destination.thread {
            let id = thread
                .parse::<i64>()
                .ok()
                .filter(|id| *id > 0)
                .ok_or_else(|| anyhow!("Invalid Telegram topic ID"))?;
            ensure!(id.to_string() == *thread, "Invalid Telegram topic ID");
            payload["message_thread_id"] = json!(id);
        } else {
            ensure!(
                !require_thread,
                "Telegram topic operation requires a topic ID"
            );
        }
        Ok(payload)
    }

    /// Whether messages into this destination go without a sound now.
    fn silent(&self, destination: &Destination) -> bool {
        self.quiet
            || destination
                .thread
                .as_ref()
                .is_some_and(|thread| self.muted.contains(thread))
    }

    /// A new message's destination fields, silent in a muted agent's topic.
    fn outgoing(&self, destination: &Destination) -> Result<Value> {
        let mut payload = self.destination(destination, false)?;
        if self.silent(destination) {
            payload["disable_notification"] = json!(true);
        }
        Ok(payload)
    }

    fn check_sent(&self, result: &Value, payload: &Value) -> Result<()> {
        ensure!(
            result["message_id"].as_i64().is_some_and(|id| id > 0)
                && result["chat"]["id"].as_i64() == Some(self.owner_id)
                && result.get("message_thread_id") == payload.get("message_thread_id"),
            "Telegram send invalid success response; outcome may be uncertain"
        );
        Ok(())
    }

    fn download_file(
        &self,
        id: &str,
        unique_id: &str,
        size: Option<u64>,
        limit: usize,
        allow_retry: bool,
    ) -> Result<Vec<u8>> {
        ensure!(
            opaque(id, MAX_FILE_ID)
                && opaque(unique_id, MAX_FILE_ID)
                && size.is_none_or(|size| size <= limit as u64),
            "Invalid or oversized Telegram file reference"
        );
        let deadline = self.download_deadline();
        let payload = json!({"file_id": id});
        let file = self.request_body_with_retry(
            "getFile",
            RequestBody::Json(&payload),
            deadline,
            allow_retry,
        )?;
        if file["file_size"]
            .as_u64()
            .is_some_and(|size| size > limit as u64)
        {
            return Err(FileTooBig.into());
        }
        let (_, returned_unique_id, _) = file_reference(&file, limit)
            .ok_or_else(|| anyhow!("Telegram returned an invalid or oversized file"))?;
        ensure!(
            returned_unique_id == unique_id,
            "Telegram returned a different file"
        );
        let path = file["file_path"]
            .as_str()
            .filter(|path| valid_file_path(path))
            .ok_or_else(|| anyhow!("Telegram returned an invalid file path"))?;
        check_stop(&self.stop)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "Telegram operation deadline exceeded");
        let url = format!("{}/file/bot{}/{path}", self.endpoint(), self.token);
        let request = self
            .agent
            .get(&url)
            .config()
            .timeout_global(Some(remaining));
        #[cfg(test)]
        let request = if self.endpoint.is_some() {
            request.https_only(false).proxy(None)
        } else {
            request
        };
        let mut response = request
            .build()
            .call()
            .map_err(|_| anyhow!("Telegram file download transport failure"))?;
        ensure!(
            response.status().as_u16() == 200,
            "Telegram file download HTTP failure"
        );
        if let Some(length) = response.headers().get("content-length") {
            let length = length
                .to_str()
                .ok()
                .and_then(|length| length.parse::<u64>().ok())
                .context("Telegram file download has an invalid length")?;
            if length > limit as u64 {
                return Err(FileTooBig.into());
            }
        }
        // ureq's limit is exclusive: reserve an EOF probe byte, then enforce the bound.
        // Only the error's kind is kept: its source can hold response fragments.
        let bytes = response
            .body_mut()
            .with_config()
            .limit(limit as u64 + 1)
            .read_to_vec()
            .map_err(|error| match error {
                ureq::Error::BodyExceedsLimit(_) => anyhow::Error::new(FileTooBig),
                _ => anyhow!("Telegram file download invalid or oversized response"),
            })?;
        check_stop(&self.stop)?;
        if bytes.len() > limit {
            return Err(FileTooBig.into());
        }
        Ok(bytes)
    }
    fn decode_updates(&self, result: &Value) -> Result<Vec<Incoming>> {
        let updates = result
            .as_array()
            .ok_or_else(|| anyhow!("Telegram returned an invalid update batch"))?;
        ensure!(
            updates.len() <= 100,
            "Telegram returned an oversized update batch"
        );
        let mut incoming = updates
            .iter()
            .map(|update| decode_update(update, self.owner_id, &self.account))
            .collect::<Result<Vec<_>>>()?;
        incoming.sort_by_key(|update| update.sequence);
        Ok(incoming)
    }

    /// An independent client for one background request with the same identity.
    fn clone_client(&self) -> Result<Self> {
        let mut poller = Self::new(self.token.clone(), self.owner_id, self.stop.clone())?;
        poller.username = self.username.clone();
        #[cfg(test)]
        {
            poller.endpoint = self.endpoint.clone();
            poller.request_timeout = self.request_timeout;
        }
        Ok(poller)
    }
}

impl Transport for Telegram {
    fn bot_username(&self) -> Option<&str> {
        self.username.as_deref()
    }

    fn audio_sender(&self) -> Result<Box<dyn super::AudioSender>> {
        Ok(Box::new(self.clone_client()?))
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

    fn platform(&self) -> &str {
        "telegram"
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
        _destinations: &[Destination],
        _history: &[super::HistoryCursor],
    ) -> Result<Vec<Incoming>> {
        let mut payload = json!({"timeout": 2, "limit": 100, "allowed_updates": []});
        if let Some(offset) = offset {
            // Negative offsets explicitly discard Telegram's pending queue.
            ensure!(
                offset >= 0,
                "Telegram polling offset must not discard pending updates"
            );
            payload["offset"] = json!(offset);
        }
        let Some(inbox) = self.inbox.clone() else {
            let result = self.request("getUpdates", &payload)?;
            return self.decode_updates(&result);
        };
        let receiver = match self.inflight.take() {
            Some((pending, receiver)) if pending == offset => receiver,
            _ => {
                let poller = self.clone_client()?;
                let (sender, receiver) = mpsc::channel();
                let notify = inbox.clone();
                thread::Builder::new()
                    .name("telegram-poll".into())
                    .spawn(move || {
                        let _ = sender.send(poller.request("getUpdates", &payload));
                        notify.notify();
                    })?;
                receiver
            }
        };
        let mut seen = inbox.generation();
        loop {
            match receiver.try_recv() {
                Ok(result) => return self.decode_updates(&result?),
                Err(mpsc::TryRecvError::Disconnected) => {
                    bail!("Telegram update poll ended without a reply")
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
            if inbox.has_events() {
                self.inflight = Some((offset, receiver));
                return Ok(Vec::new());
            }
            check_stop(&self.stop)?;
            seen = inbox.wait(seen, STOP_INTERVAL);
        }
    }

    fn set_inbox(&mut self, inbox: Arc<Inbox>) {
        self.inbox = Some(inbox);
    }

    fn created_cursor(&self, _destination: &Destination) -> Option<super::HistoryCursor> {
        None
    }

    fn groups_projects(&self) -> bool {
        false
    }

    fn create_group(&mut self, _project: &str) -> Result<String> {
        bail!("Telegram does not use project categories")
    }

    fn create(&mut self, name: &str, group: Option<&str>) -> Result<Destination> {
        ensure!(
            group.is_none(),
            "Telegram topics cannot use project categories"
        );
        let result = self.request(
            "createForumTopic",
            &json!({"chat_id": self.owner_id, "name": topic_name(name)?}),
        )?;
        let thread = result["message_thread_id"]
            .as_i64()
            .filter(|id| *id > 0)
            .ok_or_else(|| {
                anyhow!(
                    "Telegram createForumTopic invalid success response; outcome may be uncertain"
                )
            })?;
        Ok(Destination {
            channel: self.owner.clone(),
            thread: Some(thread.to_string()),
            group: None,
        })
    }

    fn rename(&mut self, destination: &Destination, name: &str) -> Result<RenameOutcome> {
        let mut payload = self.destination(destination, true)?;
        payload["name"] = json!(topic_name(name)?);
        Ok(match self.request("editForumTopic", &payload) {
            Ok(Value::Bool(true)) => RenameOutcome::Applied,
            _ => RenameOutcome::Uncertain,
        })
    }

    fn confirm_rename(&mut self, _destination: &Destination, _name: &str) -> Result<bool> {
        // Bot API has no read-only method to retrieve a private-chat topic's name.
        Ok(false)
    }

    fn delete_topic(&mut self, destination: &Destination) -> Result<()> {
        let payload = self.destination(destination, true)?;
        ensure!(
            self.request_body_with_retry(
                "deleteForumTopic",
                RequestBody::Json(&payload),
                self.deadline(),
                false,
            )? == true,
            "Telegram deleteForumTopic invalid success response; outcome may be uncertain"
        );
        Ok(())
    }

    fn render(&self, text: &str, format: Format) -> Result<Vec<Rendered>> {
        Ok(rendering::render(text, format))
    }

    fn render_progress(&self, text: &str) -> Result<Rendered> {
        Ok(rendering::render_progress(text))
    }

    fn render_styled(&self, text: &super::StyledText) -> Result<Vec<Rendered>> {
        Ok(rendering::render_styled(text))
    }

    fn render_progress_footer(
        &self,
        text: &str,
        footer: &super::StyledText,
    ) -> Result<Vec<Rendered>> {
        Ok(rendering::render_progress_footer(text, footer))
    }

    fn acknowledge_input(
        &mut self,
        destination: &Destination,
        message_id: &str,
        outcome: InputOutcome,
    ) -> Result<()> {
        let mut payload = self.destination(destination, false)?;
        let id = message_id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0 && !message_id.starts_with(['0', '+']))
            .ok_or_else(|| anyhow!("Invalid Telegram message ID"))?;
        payload.as_object_mut().unwrap().remove("message_thread_id");
        payload["message_id"] = json!(id);
        let emoji = match outcome {
            InputOutcome::Accepted => "\u{1f44d}",
            InputOutcome::Rejected => "\u{1f44e}",
        };
        payload["reaction"] = json!([{"type": "emoji", "emoji": emoji}]);
        payload["is_big"] = json!(false);
        ensure!(
            self.request_body_with_retry(
                "setMessageReaction",
                RequestBody::Json(&payload),
                self.deadline(),
                false,
            )? == true,
            "Telegram input acknowledgement returned an invalid result"
        );
        Ok(())
    }

    fn send(&mut self, destination: &Destination, message: &Rendered) -> Result<()> {
        self.send_tracked(destination, message).map(|_| ())
    }

    fn send_tracked(&mut self, destination: &Destination, message: &Rendered) -> Result<String> {
        let mut payload = self.outgoing(destination)?;
        let text = message.payload["text"]
            .as_str()
            .ok_or_else(|| anyhow!("Invalid rendered Telegram text"))?;
        ensure!(
            !text.is_empty() && text.encode_utf16().count() <= rendering::MAX_UNITS,
            "Rendered Telegram text exceeds message bounds"
        );
        let entities = message.payload["entities"]
            .as_array()
            .ok_or_else(|| anyhow!("Invalid rendered Telegram entities"))?;
        // Copy only adapter formatting and validated callback buttons: a payload
        // cannot override owner, topic, parse mode, or reply routing.
        payload["text"] = json!(text);
        payload["entities"] = json!(entities);
        payload["link_preview_options"] = json!({"is_disabled": true});
        if let Some(markup) = message.payload.get("reply_markup") {
            payload["reply_markup"] = inline_keyboard(markup)?;
        }
        let result = self.request("sendMessage", &payload)?;
        self.check_sent(&result, &payload)?;
        Ok(result["message_id"]
            .as_i64()
            .context("Missing message receipt")?
            .to_string())
    }

    fn edit(
        &mut self,
        destination: &Destination,
        message_id: &str,
        message: &Rendered,
    ) -> Result<()> {
        let expected_destination = self.destination(destination, false)?;
        let id = message_id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0 && id.to_string() == message_id)
            .ok_or_else(|| anyhow!("Invalid Telegram message ID"))?;
        let fields = message
            .payload
            .as_object()
            .ok_or_else(|| anyhow!("Invalid rendered Telegram progress"))?;
        ensure!(
            fields
                .keys()
                .all(|key| matches!(key.as_str(), "text" | "entities" | "link_preview_options"))
                && message.payload["entities"].is_array()
                && message.payload["link_preview_options"] == json!({"is_disabled": true}),
            "Telegram progress must use rendered entities without buttons or previews"
        );
        let text = message.payload["text"]
            .as_str()
            .ok_or_else(|| anyhow!("Invalid rendered Telegram text"))?;
        ensure!(
            !text.is_empty()
                && text.encode_utf16().take(rendering::MAX_UNITS + 1).count()
                    <= rendering::MAX_UNITS,
            "Rendered Telegram text exceeds message bounds"
        );
        // Telegram edits use chat/message IDs, not a topic field. Verify the
        // returned topic against the same destination used for the tracked send.
        let payload = json!({
            "chat_id": self.owner_id,
            "message_id": id,
            "text": text,
            "entities": message.payload["entities"],
            "link_preview_options": {"is_disabled": true},
        });
        let result = match self.request("editMessageText", &payload) {
            Ok(result) => result,
            Err(error) if error.is::<MessageNotModified>() => return Ok(()),
            Err(error) => return Err(error),
        };
        self.check_sent(&result, &expected_destination)?;
        ensure!(
            result["message_id"].as_i64() == Some(id),
            "Telegram edit invalid success response; outcome may be uncertain"
        );
        Ok(())
    }

    fn clear_keyboard(&mut self, destination: &Destination, message_id: &str) -> Result<()> {
        let expected = self.destination(destination, false)?;
        let id = message_id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0 && id.to_string() == message_id)
            .context("Invalid Telegram message ID")?;
        let result = match self.request(
            "editMessageReplyMarkup",
            &json!({
                "chat_id": self.owner_id,
                "message_id": id,
                "reply_markup": {"inline_keyboard": []},
            }),
        ) {
            Ok(result) => result,
            Err(error) if error.is::<MessageNotModified>() => return Ok(()),
            Err(error) => return Err(error),
        };
        self.check_sent(&result, &expected)?;
        ensure!(
            result["message_id"].as_i64() == Some(id),
            "Telegram keyboard edit invalid success response; outcome may be uncertain"
        );
        Ok(())
    }

    fn download(&mut self, photo: &RemotePhoto) -> Result<Image> {
        Image::from_bytes(self.download_file(
            &photo.id,
            &photo.unique_id,
            photo.size,
            MAX_IMAGE_BYTES,
            true,
        )?)
    }

    fn download_document(&mut self, document: &RemoteDocument) -> Result<Vec<u8>> {
        self.download_file(
            &document.id,
            &document.unique_id,
            document.size,
            MAX_DOCUMENT_BYTES,
            true,
        )
    }

    fn download_voice(&mut self, voice: &RemoteVoice) -> Result<Audio> {
        ensure!(voice.duration > 0, "Invalid Telegram voice duration");
        if voice
            .size
            .is_some_and(|size| size > MAX_VOICE_DOWNLOAD as u64)
        {
            return Err(crate::OversizedVoice(
                "This voice note is over 20 MB, more than Telegram lets Muxscope download; send it in shorter parts".into(),
            )
            .into());
        }
        let bytes = self
            .download_file(
                &voice.id,
                &voice.unique_id,
                voice.size,
                MAX_VOICE_DOWNLOAD.min(MAX_AUDIO_BYTES),
                false,
            )
            // A size Telegram did not say up front comes back as too big.
            .map_err(|error| match error.downcast_ref::<FileTooBig>() {
                Some(_) => anyhow::Error::new(crate::OversizedVoice(
                    "This voice note is over 20 MB, more than Telegram lets Muxscope download; send it in shorter parts".into(),
                )),
                None => error,
            })?;
        Audio::from_bytes(bytes)
    }

    fn send_image(
        &mut self,
        destination: &Destination,
        image: &Image,
        caption: Option<&str>,
    ) -> Result<()> {
        let payload = self.destination(destination, false)?;
        ensure!(
            caption.is_none_or(
                |caption| caption.encode_utf16().count() <= 1024 && !caption.contains('\0')
            ),
            "Telegram image caption exceeds bounds"
        );
        let converted = image.webp_photo()?;
        let image = converted.as_ref().unwrap_or(image);
        let (method, field) = if image.photo_compatible() {
            ("sendPhoto", "photo")
        } else {
            ("sendDocument", "document")
        };
        // Choose a delimiter absent from every untrusted body segment. No
        // provider filename, URL, MIME hint, or destination enters these headers.
        let boundary = format!("muxscope-image-{:016x}", RandomState::new().hash_one(0_u8));
        ensure!(
            !image
                .bytes()
                .windows(boundary.len())
                .any(|part| part == boundary.as_bytes())
                && !caption.is_some_and(|caption| caption.contains(&boundary)),
            "Telegram image multipart delimiter collision"
        );
        let mut prefix = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"chat_id\"\r\n\r\n{}\r\n",
            self.owner_id
        );
        if let Some(thread) = payload["message_thread_id"].as_i64() {
            prefix.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"message_thread_id\"\r\n\r\n{thread}\r\n"
            ));
        }
        if self.silent(destination) {
            prefix.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"disable_notification\"\r\n\r\ntrue\r\n"
            ));
        }
        if method == "sendDocument" {
            // Keep non-photo WebP files as documents, not automatically detected stickers.
            prefix.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"disable_content_type_detection\"\r\n\r\ntrue\r\n"
            ));
        }
        if let Some(caption) = caption {
            prefix.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"caption\"\r\n\r\n{caption}\r\n"
            ));
        }
        prefix.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"image.{}\"\r\nContent-Type: {}\r\n\r\n",
            image.extension(), image.mime()
        ));
        let suffix = format!("\r\n--{boundary}--\r\n");
        let content_type = format!("multipart/form-data; boundary={boundary}");
        let result = self.request_body(
            method,
            RequestBody::Multipart {
                prefix: &prefix,
                image: image.bytes(),
                suffix: &suffix,
                content_type: &content_type,
            },
            self.deadline(),
        )?;
        self.check_sent(&result, &payload)
    }

    fn request_reply(&mut self, destination: &Destination, text: &str) -> Result<String> {
        ensure!(
            !text.is_empty()
                && text.encode_utf16().count() + super::QUESTION_REPLY_PREFIX.len()
                    <= rendering::MAX_UNITS,
            "Telegram reply prompt exceeds message bounds"
        );
        let mut payload = self.outgoing(destination)?;
        payload["text"] = json!(format!("{}{text}", super::QUESTION_REPLY_PREFIX));
        payload["reply_markup"] = json!({"force_reply":true,"selective":true});
        payload["link_preview_options"] = json!({"is_disabled":true});
        let result = self.request("sendMessage", &payload)?;
        self.check_sent(&result, &payload)?;
        Ok(result["message_id"]
            .as_i64()
            .context("Missing reply prompt receipt")?
            .to_string())
    }

    fn answer_callback(&mut self, id: &str, text: &str) -> Result<()> {
        ensure!(
            opaque(id, MAX_CALLBACK_ID)
                && text.encode_utf16().count() <= 200
                && !text.chars().any(char::is_control),
            "Invalid Telegram callback answer"
        );
        ensure!(
            self.request(
                "answerCallbackQuery",
                &json!({"callback_query_id": id, "text": text})
            )? == true,
            "Telegram answerCallbackQuery invalid success response; outcome may be uncertain"
        );
        Ok(())
    }
}

impl super::AudioSender for Telegram {
    fn send(&mut self, destination: &Destination, audio: &crate::speech::Audio) -> Result<()> {
        let payload = self.destination(destination, false)?;
        check_stop(&self.stop)?;
        ensure!(
            audio.bytes.len() > 44
                && audio.bytes.len() <= 32 * 1024 * 1024
                && audio.bytes.starts_with(b"RIFF")
                && audio.bytes.get(8..12) == Some(b"WAVE"),
            "Invalid speech WAV attachment"
        );
        let boundary = format!("muxscope-audio-{:016x}", RandomState::new().hash_one(0_u8));
        ensure!(
            !audio
                .bytes
                .windows(boundary.len())
                .any(|part| part == boundary.as_bytes()),
            "Telegram audio multipart delimiter collision"
        );
        let mut prefix = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"chat_id\"\r\n\r\n{}\r\n",
            self.owner_id
        );
        if let Some(thread) = payload["message_thread_id"].as_i64() {
            prefix.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"message_thread_id\"\r\n\r\n{thread}\r\n"
            ));
        }
        prefix.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"document\"; filename=\"reply.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        ));
        let suffix = format!("\r\n--{boundary}--\r\n");
        let content_type = format!("multipart/form-data; boundary={boundary}");
        // WAV is a document: Telegram's sendAudio/sendVoice require other formats.
        // Do not replay even an explicitly rejected upload automatically.
        let result = self.request_body_with_retry(
            "sendDocument",
            RequestBody::Multipart {
                prefix: &prefix,
                image: &audio.bytes,
                suffix: &suffix,
                content_type: &content_type,
            },
            self.deadline(),
            false,
        )?;
        self.check_sent(&result, &payload)
    }
}

fn decode_update(update: &Value, owner: i64, account: &str) -> Result<Incoming> {
    let sequence = update["update_id"]
        .as_i64()
        .filter(|id| *id >= 0 && *id < i64::MAX)
        .ok_or_else(|| anyhow!("Telegram update is missing a valid sequence"))?;
    let query = update.get("callback_query");
    let message = query.map_or(&update["message"], |query| &query["message"]);
    let channel = message["chat"]["id"]
        .as_i64()
        .map(|id| id.to_string())
        .unwrap_or_default();
    let thread = message["message_thread_id"]
        .as_i64()
        .filter(|id| *id > 0)
        .map(|id| id.to_string());
    let mut incoming = Incoming {
        sequence,
        message_id: None,
        history: None,
        destination: Destination {
            channel,
            thread,
            group: None,
        },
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
    };
    // An update has one event. Unknown, edited, service, and mixed events fail
    // closed, without deriving authorization or content from nested messages.
    let event = if query.is_some() {
        "callback_query"
    } else {
        "message"
    };
    if !update.as_object().is_some_and(|object| {
        object.len() == 2 && object.keys().all(|key| key == "update_id" || key == event)
    }) || message["chat"]["type"] != "private"
        || message["chat"]["id"].as_i64() != Some(owner)
        || (message.get("message_thread_id").is_some() && incoming.destination.thread.is_none())
        || (message["is_topic_message"] == true && incoming.destination.thread.is_none())
    {
        return Ok(incoming);
    }
    if query.is_none()
        && message["from"]["id"].as_i64() == Some(owner)
        && message["from"]["is_bot"] == false
        && let Some(group) = message["media_group_id"]
            .as_str()
            .filter(|id| opaque(id, 128))
    {
        incoming.media_group_id = Some(group.to_owned());
        incoming.authorized = true;
        incoming.message_id = message["message_id"]
            .as_i64()
            .filter(|id| *id > 0)
            .map(|id| id.to_string());
        incoming.album_invalid = true;
    }
    if !message["date"].as_i64().is_some_and(|date| date > 0)
        || !message["message_id"].as_i64().is_some_and(|id| id > 0)
        || (message.get("media_group_id").is_some() && incoming.media_group_id.is_none())
    {
        return Ok(incoming);
    }
    if let Some(query) = query {
        if !query.as_object().is_some_and(|query| {
            query.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "id" | "from" | "message" | "chat_instance" | "data"
                )
            })
        }) || query["from"]["id"].as_i64() != Some(owner)
            || query["from"]["is_bot"] != false
            || message["from"]["is_bot"] != true
            || message["from"]["id"]
                .as_i64()
                .map(|id| id.to_string())
                .as_deref()
                != Some(account)
            || message_content(message, true).is_none()
        {
            return Ok(incoming);
        }
        if let (Some(id), Some(data)) = (
            query["id"]
                .as_str()
                .filter(|id| opaque(id, MAX_CALLBACK_ID)),
            query["data"].as_str().filter(|data| callback_data(data)),
        ) {
            incoming.authorized = true;
            incoming.callback = Some(Callback {
                id: id.to_owned(),
                data: data.to_owned(),
                message_id: message["message_id"].as_i64().unwrap().to_string(),
            });
        }
    } else if message["from"]["id"].as_i64() == Some(owner)
        && message["from"]["is_bot"] == false
        && let Some(MessageContent {
            text,
            photo,
            voice,
            document,
        }) = message_content(message, false)
    {
        let reply = &message["reply_to_message"];
        if reply.get("voice").is_some() {
            if reply["from"]["id"].as_i64() != Some(owner)
                || reply["from"]["is_bot"] != false
                || reply["chat"]["id"].as_i64() != Some(owner)
                || reply["chat"]["type"] != "private"
                || reply.get("message_thread_id") != message.get("message_thread_id")
                || !reply["message_id"].as_i64().is_some_and(|id| id > 0)
                || !reply["date"].as_i64().is_some_and(|date| date > 0)
            {
                return Ok(incoming);
            }
            let Some(MessageContent {
                text: None,
                photo: None,
                voice: Some(voice),
                document: None,
            }) = message_content(reply, false)
            else {
                return Ok(incoming);
            };
            incoming.reply_voice = Some(voice);
        }
        // Presence matters: invalid referenced media must not become a new text turn.
        if reply.get("photo").is_some() || reply.get("document").is_some() {
            let bot = reply["from"]["is_bot"] == true
                && reply["from"]["id"]
                    .as_i64()
                    .map(|id| id.to_string())
                    .as_deref()
                    == Some(account);
            let owner =
                reply["from"]["id"].as_i64() == Some(owner) && reply["from"]["is_bot"] == false;
            if (!owner && !bot)
                || reply["chat"]["id"] != message["chat"]["id"]
                || reply["chat"]["type"] != "private"
                || reply.get("message_thread_id") != message.get("message_thread_id")
                || (reply["is_topic_message"] == true && incoming.destination.thread.is_none())
                || !reply["message_id"].as_i64().is_some_and(|id| id > 0)
                || !reply["date"].as_i64().is_some_and(|date| date > 0)
            {
                return Ok(incoming);
            }
            match message_content(reply, bot) {
                Some(MessageContent {
                    text: caption,
                    photo: Some(photo),
                    voice: None,
                    document: None,
                }) => {
                    incoming.reply_photo = Some(ReplyPhoto {
                        photo,
                        caption: caption.map(str::to_owned),
                    });
                }
                Some(MessageContent {
                    text: caption,
                    photo: None,
                    voice: None,
                    document: Some(document),
                }) => {
                    incoming.reply_document = Some(ReplyDocument {
                        document,
                        caption: caption.map(str::to_owned),
                    });
                }
                _ => return Ok(incoming),
            }
        }
        if reply["from"]["is_bot"] == true
            && reply["from"]["id"]
                .as_i64()
                .map(|id| id.to_string())
                .as_deref()
                == Some(account)
            && (reply["text"].as_str().is_some_and(|text| {
                text.starts_with(super::QUESTION_REPLY_PREFIX)
                    || text.starts_with(super::QUESTION_PREFIX)
            }) || reply["reply_markup"]["inline_keyboard"]
                .as_array()
                .is_some_and(|rows| {
                    rows.iter()
                        .filter_map(Value::as_array)
                        .flatten()
                        .any(|button| {
                            button["callback_data"].as_str().is_some_and(|data| {
                                data.starts_with("q:") || data.starts_with("w:")
                            })
                        })
                }))
        {
            let id = reply["message_id"].as_i64().filter(|id| *id > 0);
            if reply["chat"]["id"].as_i64() != Some(owner)
                || reply["chat"]["type"] != "private"
                || reply.get("message_thread_id") != message.get("message_thread_id")
                || id.is_none()
            {
                return Ok(incoming);
            }
            incoming.reply_to = id.map(|id| id.to_string());
        }
        // Any other replied-to text message is quoted context, or the part of
        // it the owner selected. A topic's service root is not a text message.
        if incoming.reply_to.is_none()
            && let Some(quoted) = reply["text"].as_str()
        {
            let bot = reply["from"]["is_bot"] == true
                && reply["from"]["id"]
                    .as_i64()
                    .map(|id| id.to_string())
                    .as_deref()
                    == Some(account);
            let owner =
                reply["from"]["id"].as_i64() == Some(owner) && reply["from"]["is_bot"] == false;
            if (!owner && !bot)
                || reply["chat"]["id"] != message["chat"]["id"]
                || reply["chat"]["type"] != "private"
                || reply.get("message_thread_id") != message.get("message_thread_id")
                || (reply["is_topic_message"] == true && incoming.destination.thread.is_none())
                || !reply["message_id"].as_i64().is_some_and(|id| id > 0)
                || !reply["date"].as_i64().is_some_and(|date| date > 0)
            {
                return Ok(incoming);
            }
            let selected = message["quote"]["text"]
                .as_str()
                .filter(|part| !part.trim().is_empty() && quoted.contains(*part));
            incoming.reply_text = Some(ReplyText {
                text: selected.unwrap_or(quoted).to_owned(),
                owner,
            });
        }
        incoming.authorized = true;
        incoming.message_id = Some(message["message_id"].as_i64().unwrap().to_string());
        incoming.text = text.map(str::to_owned);
        incoming.photo = photo;
        incoming.document = document;
        incoming.voice = voice;
        incoming.album_invalid = incoming.media_group_id.is_some()
            && ((incoming.photo.is_none() && incoming.document.is_none())
                || incoming.voice.is_some()
                || incoming.reply_to.is_some());
    }
    Ok(incoming)
}

#[derive(Default)]
struct MessageContent<'a> {
    text: Option<&'a str>,
    photo: Option<RemotePhoto>,
    voice: Option<RemoteVoice>,
    document: Option<RemoteDocument>,
}

fn message_content(message: &Value, bot_message: bool) -> Option<MessageContent<'_>> {
    // Deliberately exclude edit_date, service fields, other media and sender_chat.
    // Forwarding metadata describes the original message, never the sender who
    // authorizes this input. Telegram may include both origin and forward_* fields.
    if !message.as_object()?.keys().all(|key| {
        matches!(
            key.as_str(),
            "message_id"
                | "message_thread_id"
                | "from"
                | "date"
                | "chat"
                | "text"
                | "entities"
                | "is_topic_message"
                | "reply_to_message"
                | "external_reply"
                | "quote"
                | "reply_to_story"
                | "forward_origin"
                | "forward_from"
                | "forward_from_chat"
                | "forward_from_message_id"
                | "forward_signature"
                | "forward_sender_name"
                | "forward_date"
                | "is_automatic_forward"
                | "has_protected_content"
                | "link_preview_options"
                | "effect_id"
                | "photo"
                | "document"
                | "voice"
                | "caption"
                | "caption_entities"
                | "show_caption_above_media"
                | "has_media_spoiler"
                | "media_group_id"
        ) || (bot_message && key == "reply_markup")
    }) {
        return None;
    }
    // A native voice note is never a text command, image caption, or callback.
    // Check key presence, not value, so malformed/mixed voice cannot fall through.
    if let Some(voice) = message.get("voice") {
        if bot_message
            || [
                "text",
                "entities",
                "photo",
                "document",
                "caption",
                "caption_entities",
                "show_caption_above_media",
                "has_media_spoiler",
                "media_group_id",
                "link_preview_options",
            ]
            .iter()
            .any(|key| message.get(*key).is_some())
        {
            return None;
        }
        return Some(MessageContent {
            voice: Some(remote_voice(voice)?),
            ..Default::default()
        });
    }
    match (
        message.get("text"),
        message.get("photo"),
        message.get("document"),
    ) {
        (Some(text), None, None) if message.get("caption").is_none() => {
            let text = text.as_str()?;
            (!text.is_empty() && text.encode_utf16().count() <= rendering::MAX_UNITS).then_some(
                MessageContent {
                    text: Some(text),
                    ..Default::default()
                },
            )
        }
        (None, photo, document) if photo.is_some() != document.is_some() => {
            let caption = match message.get("caption") {
                Some(caption) => {
                    let caption = caption.as_str()?;
                    if caption.encode_utf16().count() > 1024 {
                        return None;
                    }
                    Some(caption)
                }
                None => None,
            };
            let file = if let Some(photo) = photo {
                let sizes = photo.as_array()?;
                if sizes.is_empty() || sizes.len() > 32 {
                    return None;
                }
                let mut largest = None;
                let mut largest_area = 0;
                for size in sizes {
                    let width = size["width"].as_u64().filter(|width| *width > 0)?;
                    let height = size["height"].as_u64().filter(|height| *height > 0)?;
                    let area = width.checked_mul(height)?;
                    if area > largest_area {
                        largest = Some(size);
                        largest_area = area;
                    }
                }
                largest?
            } else {
                let document = document?;
                if !matches!(
                    document["mime_type"].as_str(),
                    Some("image/jpeg" | "image/png" | "image/webp")
                ) {
                    return Some(MessageContent {
                        text: caption,
                        document: Some(remote_document(document)?),
                        ..Default::default()
                    });
                }
                document
            };
            Some(MessageContent {
                text: caption,
                photo: Some(remote_photo(file)?),
                ..Default::default()
            })
        }
        _ => None,
    }
}

fn remote_photo(file: &Value) -> Option<RemotePhoto> {
    let (id, unique_id, size) = file_reference(file, MAX_IMAGE_BYTES)?;
    Some(RemotePhoto {
        id: id.to_owned(),
        unique_id: unique_id.to_owned(),
        size,
    })
}

fn remote_document(file: &Value) -> Option<RemoteDocument> {
    let (id, unique_id, size) = file_reference(file, MAX_DOCUMENT_BYTES)?;
    // Preserve hints verbatim for quoted presentation; never interpret them as paths or commands.
    let metadata = |key| match file.get(key) {
        Some(value) => value.as_str().map(|value| Some(value.to_owned())),
        None => Some(None),
    };
    Some(RemoteDocument {
        id: id.to_owned(),
        unique_id: unique_id.to_owned(),
        size,
        file_name: metadata("file_name")?,
        mime_type: metadata("mime_type")?,
    })
}

fn remote_voice(file: &Value) -> Option<RemoteVoice> {
    if !file.as_object()?.keys().all(|key| {
        matches!(
            key.as_str(),
            "file_id" | "file_unique_id" | "duration" | "mime_type" | "file_size"
        )
    }) {
        return None;
    }
    if let Some(mime) = file.get("mime_type")
        && !matches!(
            mime.as_str(),
            Some(
                "audio/ogg"
                    | "audio/opus"
                    | "audio/mpeg"
                    | "audio/mp4"
                    | "audio/x-m4a"
                    | "audio/wav"
                    | "audio/x-wav"
            )
        )
    {
        return None;
    }
    // Any length: past the voice limit only its start is transcribed, and an
    // oversized file is told, both by the router, never dropped here.
    let duration = file["duration"]
        .as_u64()
        .filter(|duration| *duration > 0 && *duration <= u64::from(u32::MAX))?;
    let (id, unique_id, size) = file_reference(file, MAX_VOICE_REFERENCE)?;
    Some(RemoteVoice {
        id: id.to_owned(),
        unique_id: unique_id.to_owned(),
        size,
        duration: duration as u32,
    })
}

fn file_reference(file: &Value, limit: usize) -> Option<(&str, &str, Option<u64>)> {
    let id = file["file_id"]
        .as_str()
        .filter(|id| opaque(id, MAX_FILE_ID))?;
    let unique_id = file["file_unique_id"]
        .as_str()
        .filter(|id| opaque(id, MAX_FILE_ID))?;
    let size = match file.get("file_size") {
        Some(size) => Some(size.as_u64().filter(|size| *size <= limit as u64)?),
        None => None,
    };
    Some((id, unique_id, size))
}

fn opaque(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && !value
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
}

fn callback_data(data: &str) -> bool {
    !data.is_empty() && data.len() <= 64 && !data.chars().any(char::is_control)
}

fn valid_file_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-'))
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn inline_keyboard(markup: &Value) -> Result<Value> {
    let object = markup
        .as_object()
        .filter(|object| object.len() == 1)
        .ok_or_else(|| anyhow!("Invalid Telegram inline keyboard"))?;
    let rows = object
        .get("inline_keyboard")
        .and_then(Value::as_array)
        .filter(|rows| !rows.is_empty() && rows.len() <= 32)
        .ok_or_else(|| anyhow!("Invalid Telegram inline keyboard"))?;
    let mut total = 0;
    for row in rows {
        let buttons = row
            .as_array()
            .filter(|row| !row.is_empty() && row.len() <= 8)
            .ok_or_else(|| anyhow!("Invalid Telegram inline keyboard row"))?;
        total += buttons.len();
        ensure!(
            total <= 32,
            "Telegram inline keyboard exceeds button bounds"
        );
        for button in buttons {
            ensure!(
                button.as_object().is_some_and(|button| button.len() == 2
                    && button
                        .keys()
                        .all(|key| key == "text" || key == "callback_data"))
                    && button["text"].as_str().is_some_and(|text| !text.is_empty()
                        && text.encode_utf16().count() <= 128
                        && !text.chars().any(char::is_control))
                    && button["callback_data"].as_str().is_some_and(callback_data),
                "Invalid Telegram inline keyboard button"
            );
        }
    }
    Ok(markup.clone())
}

fn token_account(token: &str) -> Result<String> {
    let (id, secret) = token
        .split_once(':')
        .ok_or_else(|| anyhow!("Invalid Telegram bot credential"))?;
    ensure!(
        !id.is_empty()
            && id.bytes().all(|byte| byte.is_ascii_digit())
            && !id.starts_with('0')
            && id.parse::<i64>().is_ok_and(|id| id > 0)
            && (30..=128).contains(&secret.len())
            && secret
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'),
        "Invalid Telegram bot credential"
    );
    Ok(id.to_owned())
}

fn topic_name(name: &str) -> Result<&str> {
    let name = name.trim();
    ensure!(
        !name.is_empty() && !name.chars().any(char::is_control),
        "Invalid Telegram topic name"
    );
    let mut units = 0;
    for (index, character) in name.char_indices() {
        units += character.len_utf16();
        if units > 128 {
            return Ok(&name[..index]);
        }
    }
    Ok(name)
}

fn check_stop(stop: &AtomicBool) -> Result<()> {
    ensure!(
        !stop.load(Ordering::Relaxed),
        "Telegram messaging is stopping"
    );
    Ok(())
}

fn wait_until(deadline: Instant, stop: &AtomicBool) -> Result<()> {
    loop {
        check_stop(stop)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        thread::sleep(remaining.min(STOP_INTERVAL));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use std::{
        collections::VecDeque,
        io::{ErrorKind, Write},
        net::{TcpListener, TcpStream},
        sync::mpsc,
    };

    #[test]
    fn input_acknowledgement_targets_exact_user_message_over_native_http() {
        for (outcome, emoji) in [
            (InputOutcome::Accepted, "\u{1f44d}"),
            (InputOutcome::Rejected, "\u{1f44e}"),
        ] {
            let server = Server::new(vec![
                identity(),
                Reply::json(200, json!({"ok": true, "result": true})),
            ]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let incoming =
                decode_update(&json!({"update_id": 900, "message": message()}), 42, "123").unwrap();
            assert!(incoming.authorized);
            assert_eq!(incoming.sequence, 900);
            assert_eq!(incoming.message_id.as_deref(), Some("8"));
            bot.acknowledge_input(
                &incoming.destination,
                incoming.message_id.as_deref().unwrap(),
                outcome,
            )
            .unwrap();
            let requests: Vec<_> = server.raw_requests.try_iter().collect();
            assert_eq!(requests.len(), 2);
            assert_eq!(
                requests[1].0,
                format!("/bot{}/setMessageReaction", test_token())
            );
            assert!(requests[1].1.starts_with("POST "));
            assert_eq!(
                serde_json::from_slice::<Value>(&requests[1].2).unwrap(),
                json!({
                    "chat_id": 42,
                    "message_id": 8,
                    "reaction": [{"type": "emoji", "emoji": emoji}],
                    "is_big": false,
                })
            );
        }
    }

    #[test]
    fn input_acknowledgement_rejects_failures_without_retry() {
        for outcome in [InputOutcome::Accepted, InputOutcome::Rejected] {
            for reply in [
                Reply::json(200, json!({"ok": true, "result": false})),
                Reply::json(200, json!({"ok": true, "result": {}})),
                Reply::json(400, json!({"ok": false, "error_code": 400})),
                Reply::json(200, json!({"ok": false, "error_code": 400})),
                Reply::json(
                    429,
                    json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 0}}),
                ),
                Reply::json(
                    200,
                    json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 0}}),
                ),
                Reply::bytes(b"invalid json".to_vec()),
                Reply {
                    disconnect: true,
                    ..Reply::bytes(Vec::new())
                },
                Reply {
                    delay: Duration::from_secs(1),
                    ..Reply::json(200, json!({"ok": true, "result": true}))
                },
            ] {
                let server = Server::new(vec![identity(), reply]);
                let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
                bot.request_timeout = Duration::from_millis(500);
                let error = bot
                    .acknowledge_input(&destination(), "8", outcome)
                    .unwrap_err();
                let error = format!("{error:#}");
                assert!(!error.contains(&test_token()) && !error.contains("http"));
                assert_eq!(
                    server
                        .requests()
                        .iter()
                        .map(|(method, _)| method.as_str())
                        .collect::<Vec<_>>(),
                    ["getMe", "setMessageReaction"]
                );
            }
        }
    }

    #[test]
    fn input_acknowledgement_validates_target_before_network() {
        let server = Server::new(vec![identity()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        for outcome in [InputOutcome::Accepted, InputOutcome::Rejected] {
            for id in ["", "0", "-1", "08", "+8", " 8", "9223372036854775808"] {
                assert!(
                    bot.acknowledge_input(&destination(), id, outcome).is_err(),
                    "{id}"
                );
            }
            let mut invalid = vec![destination(); 4];
            invalid[0].channel = "43".into();
            invalid[1].group = Some("7".into());
            invalid[2].thread = Some("0".into());
            invalid[3].thread = Some("07".into());
            for destination in invalid {
                assert!(bot.acknowledge_input(&destination, "8", outcome).is_err());
            }
        }
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn incoming_message_id_excludes_untrusted_updates_and_callback_prompts() {
        let callback = decode_update(
            &json!({"update_id": 900, "callback_query": callback_query()}),
            42,
            "123",
        )
        .unwrap();
        assert!(callback.authorized);
        assert_eq!(callback.callback.unwrap().message_id, "8");
        assert!(callback.message_id.is_none());
        for id in [Value::Null, json!(0), json!(-1), json!("8"), json!(1.5)] {
            let mut message = message();
            message["message_id"] = id;
            let incoming =
                decode_update(&json!({"update_id": 900, "message": message}), 42, "123").unwrap();
            assert_eq!(incoming.sequence, 900);
            assert!(!incoming.authorized);
            assert!(incoming.message_id.is_none());
        }
        let mut reply = message();
        let mut original = message();
        original["message_id"] = json!(99);
        reply["reply_to_message"] = original;
        let incoming =
            decode_update(&json!({"update_id": 900, "message": reply}), 42, "123").unwrap();
        assert!(incoming.authorized);
        assert_eq!(incoming.message_id.as_deref(), Some("8"));
    }

    #[test]
    fn speech_upload_rejects_foreign_receipts_and_never_retries() {
        for reply in [
            Reply::json(
                200,
                json!({"ok":true,"result":{
                    "message_id":91,"chat":{"id":42},"message_thread_id":8
                }}),
            ),
            Reply::json(429, json!({"ok":false,"parameters":{"retry_after":0}})),
            Reply {
                disconnect: true,
                ..Reply::bytes(Vec::new())
            },
        ] {
            let server = Server::new(vec![identity(), reply]);
            let bot = server.connect(Arc::new(AtomicBool::new(false)));
            let mut sender = bot.audio_sender().unwrap();
            let error = sender
                .send(&destination(), &crate::speech::Audio { bytes: wav() })
                .unwrap_err()
                .to_string();
            assert!(!error.contains(&test_token()) && !error.contains("http"));
            assert_eq!(
                server
                    .requests()
                    .iter()
                    .map(|(method, _)| method.as_str())
                    .collect::<Vec<_>>(),
                ["getMe", "sendDocument"]
            );
        }
    }

    #[test]
    fn speech_upload_rejects_foreign_destination_before_network() {
        let server = Server::new(vec![identity()]);
        let bot = server.connect(Arc::new(AtomicBool::new(false)));
        let mut sender = bot.audio_sender().unwrap();
        let mut foreign = destination();
        foreign.channel = "43".into();
        assert!(
            sender
                .send(&foreign, &crate::speech::Audio { bytes: wav() })
                .is_err()
        );
        assert_eq!(server.requests().len(), 1);
    }

    struct Reply {
        status: u16,
        body: Vec<u8>,
        disconnect: bool,
        delay: Duration,
        stop: Option<Arc<AtomicBool>>,
        headers: String,
        chunked: bool,
    }

    impl Reply {
        fn json(status: u16, body: Value) -> Self {
            Self {
                status,
                body: serde_json::to_vec(&body).unwrap(),
                disconnect: false,
                delay: Duration::ZERO,
                stop: None,
                headers: String::new(),
                chunked: false,
            }
        }

        fn bytes(body: Vec<u8>) -> Self {
            Self {
                body,
                ..Self::json(200, json!({}))
            }
        }
    }

    struct Server {
        endpoint: String,
        requests: mpsc::Receiver<(String, Value)>,
        raw_requests: mpsc::Receiver<(String, String, Vec<u8>)>,
        stop: Arc<AtomicBool>,
        worker: Option<thread::JoinHandle<()>>,
    }

    impl Server {
        fn new(replies: Vec<Reply>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
            let (captured, requests) = mpsc::channel();
            let (raw_captured, raw_requests) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let stopping = stop.clone();
            let worker = thread::spawn(move || {
                let mut replies: VecDeque<_> = replies.into();
                while !stopping.load(Ordering::Relaxed) {
                    let (mut stream, _) = match listener.accept() {
                        Ok(connection) => connection,
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                            continue;
                        }
                        Err(_) => return,
                    };
                    // macOS hands on the listener's nonblocking mode.
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    stream
                        .set_write_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    if let Some((path, headers, body)) = read_request(&mut stream) {
                        let method = path.rsplit('/').next().unwrap().to_owned();
                        let payload = serde_json::from_slice(&body).unwrap_or(Value::Null);
                        let _ = captured.send((method, payload));
                        let _ = raw_captured.send((path, headers, body));
                    } else {
                        continue;
                    }
                    let reply = replies
                        .pop_front()
                        .unwrap_or_else(|| Reply::json(500, json!({"ok": false})));
                    if let Some(stop) = &reply.stop {
                        stop.store(true, Ordering::Relaxed);
                    }
                    if reply.disconnect {
                        continue;
                    }
                    let _ = wait_until(Instant::now() + reply.delay, &stopping);
                    if stopping.load(Ordering::Relaxed) {
                        return;
                    }
                    let length = if reply.chunked {
                        String::from("Transfer-Encoding: chunked\r\n")
                    } else {
                        format!("Content-Length: {}\r\n", reply.body.len())
                    };
                    let header = format!(
                        "HTTP/1.1 {} Test\r\nContent-Type: application/octet-stream\r\n{length}{}Connection: close\r\n\r\n",
                        reply.status, reply.headers
                    );
                    let _ = stream.write_all(header.as_bytes());
                    if reply.chunked {
                        let _ = write!(stream, "{:x}\r\n", reply.body.len());
                        let _ = stream.write_all(&reply.body);
                        let _ = stream.write_all(b"\r\n0\r\n\r\n");
                    } else {
                        let _ = stream.write_all(&reply.body);
                    }
                }
            });
            Self {
                endpoint,
                requests,
                stop,
                raw_requests,
                worker: Some(worker),
            }
        }

        fn connect(&self, stop: Arc<AtomicBool>) -> Telegram {
            Telegram::connect_for_test(&settings(), stop, &self.endpoint, &test_token()).unwrap()
        }

        fn requests(&self) -> Vec<(String, Value)> {
            self.requests.try_iter().collect()
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            self.worker.take().unwrap().join().unwrap();
        }
    }

    fn read_request(stream: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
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
        let path = headers
            .lines()
            .next()?
            .split_whitespace()
            .nth(1)?
            .to_owned();
        let length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        if length > MAX_IMAGE_BYTES + 16 * 1024 {
            return None;
        }
        let mut body = vec![0; length];
        stream.read_exact(&mut body).ok()?;
        Some((path, headers, body))
    }

    fn settings() -> TelegramSettings {
        TelegramSettings {
            owner_id: 42,
            token: muxscope_credentials::TokenSource::Env {
                env: "MUXSCOPE_TEST_TELEGRAM_TOKEN".to_owned(),
            },
        }
    }

    fn test_token() -> String {
        format!("123:{}", "x".repeat(35))
    }

    fn identity() -> Reply {
        Reply::json(
            200,
            json!({"ok": true, "result": {"id": 123, "is_bot": true, "has_topics_enabled": true}}),
        )
    }

    fn sent() -> Reply {
        Reply::json(
            200,
            json!({"ok": true, "result": {"message_id": 8, "chat": {"id": 42}, "message_thread_id": 7}}),
        )
    }

    fn destination() -> Destination {
        Destination {
            channel: "42".to_owned(),
            thread: Some("7".to_owned()),
            group: None,
        }
    }

    fn message() -> Value {
        json!({"message_id": 8, "message_thread_id": 7, "date": 1, "chat": {"id": 42, "type": "private"}, "from": {"id": 42, "is_bot": false}, "text": "owner request"})
    }

    #[test]
    fn core_events_cut_a_long_poll_short_and_its_reply_is_used_once() {
        let mut slow = Reply::json(
            200,
            json!({"ok": true, "result": [{"update_id": 10, "message": message()}]}),
        );
        slow.delay = Duration::from_secs(5);
        let server = Server::new(vec![identity(), slow]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let inbox = Arc::new(Inbox::default());
        bot.set_inbox(inbox.clone());
        let pusher = {
            let inbox = inbox.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(50));
                inbox.push(muxscope_protocol::Event::Agents);
            })
        };
        let started = Instant::now();
        assert!(bot.poll(Some(10), &[], &[]).unwrap().is_empty());
        // Not cut short, the poll would wait the reply's 5 s.
        assert!(started.elapsed() < Duration::from_secs(3));
        pusher.join().unwrap();
        inbox.take();
        // The same offset reuses the request already in flight.
        let updates = bot.poll(Some(10), &[], &[]).unwrap();
        assert_eq!(
            updates
                .iter()
                .map(|update| update.sequence)
                .collect::<Vec<_>>(),
            [10]
        );
        let polls = server
            .requests()
            .into_iter()
            .filter(|(method, _)| method == "getUpdates")
            .count();
        assert_eq!(polls, 1);
    }

    #[test]
    fn polling_keeps_sequences_but_only_accepts_owner_text() {
        let mut variants = vec![message(); 8];
        variants[1]["from"]["id"] = json!(43);
        variants[2]["from"]["is_bot"] = json!(true);
        variants[3]["chat"]["type"] = json!("supergroup");
        variants[4]["chat"]["id"] = json!(43);
        variants[5]["sender_chat"] = json!({"id": 42});
        variants[6]["photo"] = json!([{"file_id": "media"}]);
        variants[7]["forum_topic_created"] = json!({"name": "service"});
        let mut updates: Vec<_> = variants
            .into_iter()
            .enumerate()
            .map(|(index, message)| json!({"update_id": index as i64 + 10, "message": message}))
            .collect();
        updates.push(json!({"update_id": 18, "edited_message": message()}));
        updates.push(json!({"update_id": 19, "callback_query": {"message": message(), "data": "never execute"}}));
        let server = Server::new(vec![
            identity(),
            Reply::json(200, json!({"ok": true, "result": updates})),
            Reply::json(200, json!({"ok": true, "result": []})),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let updates = bot.poll(None, &[], &[]).unwrap();
        assert_eq!(
            updates
                .iter()
                .map(|update| update.sequence)
                .collect::<Vec<_>>(),
            (10..20).collect::<Vec<_>>()
        );
        assert_eq!(updates[0].destination, destination());
        assert_eq!(updates[0].text.as_deref(), Some("owner request"));
        assert!(updates[0].authorized);
        assert_eq!(updates[0].message_id.as_deref(), Some("8"));
        assert!(
            updates[1..]
                .iter()
                .all(|update| update.message_id.is_none())
        );
        assert!(
            updates[1..]
                .iter()
                .all(|update| !update.authorized && update.text.is_none())
        );
        bot.poll(Some(20), &[], &[]).unwrap();
        let requests = server.requests();
        assert!(requests[1].1.get("offset").is_none());
        assert_eq!(requests[2].1["offset"], 20);
        assert!(
            requests
                .iter()
                .all(|(_, payload)| payload.get("drop_pending_updates").is_none())
        );
    }

    #[test]
    fn lost_rename_receipt_is_uncertain_and_cannot_be_confirmed_or_replayed() {
        let server = Server::new(vec![
            identity(),
            Reply {
                disconnect: true,
                ..Reply::json(200, json!({"ok": true, "result": true}))
            },
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        assert_eq!(
            bot.rename(&destination(), "updated name").unwrap(),
            RenameOutcome::Uncertain
        );
        assert!(!bot.confirm_rename(&destination(), "updated name").unwrap());
        assert_eq!(
            server
                .requests()
                .iter()
                .map(|request| request.0.as_str())
                .collect::<Vec<_>>(),
            ["getMe", "editForumTopic"]
        );
    }

    #[test]
    fn lifecycle_and_send_cannot_escape_owner_or_topic() {
        let server = Server::new(vec![
            identity(),
            Reply::json(200, json!({"ok": true, "result": {"message_thread_id": 7}})),
            Reply::json(200, json!({"ok": true, "result": true})),
            sent(),
            Reply::json(200, json!({"ok": true, "result": true})),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let topic = bot.create("work", None).unwrap();
        assert_eq!(topic, destination());
        assert_eq!(
            bot.rename(&topic, "renamed").unwrap(),
            RenameOutcome::Applied
        );
        let mut rendered = bot
            .render("<b>literal</b>", Format::Plain)
            .unwrap()
            .remove(0);
        rendered.payload["chat_id"] = json!(900);
        rendered.payload["message_thread_id"] = json!(900);
        rendered.payload["parse_mode"] = json!("HTML");
        bot.send(&topic, &rendered).unwrap();
        bot.delete_topic(&topic).unwrap();
        let forbidden = Destination {
            channel: "900".to_owned(),
            thread: topic.thread.clone(),
            group: None,
        };
        assert!(bot.send(&forbidden, &rendered).is_err());
        assert!(bot.rename(&forbidden, "not allowed").is_err());
        assert!(bot.delete_topic(&forbidden).is_err());
        assert!(
            bot.delete_topic(&Destination {
                channel: "42".into(),
                thread: None,
                group: None,
            })
            .is_err()
        );
        let requests = server.requests();
        assert_eq!(
            requests
                .iter()
                .map(|request| request.0.as_str())
                .collect::<Vec<_>>(),
            [
                "getMe",
                "createForumTopic",
                "editForumTopic",
                "sendMessage",
                "deleteForumTopic"
            ]
        );
        assert!(
            requests[1..]
                .iter()
                .all(|(_, payload)| payload["chat_id"] == 42)
        );
        assert!(
            requests[2..]
                .iter()
                .all(|(_, payload)| payload["message_thread_id"] == 7)
        );
        assert_eq!(requests[3].1["text"], "<b>literal</b>");
        assert!(requests[3].1.get("parse_mode").is_none());
    }

    #[test]
    fn topic_deletion_never_retries_a_failed_request() {
        for reply in [
            Reply::json(
                429,
                json!({"ok":false,"error_code":429,"parameters":{"retry_after":1}}),
            ),
            Reply {
                disconnect: true,
                ..Reply::json(200, json!({"ok":true,"result":true}))
            },
            Reply::json(200, json!({"ok":true,"result":false})),
        ] {
            let server = Server::new(vec![
                identity(),
                reply,
                Reply::json(200, json!({"ok":true,"result":true})),
            ]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            assert!(bot.delete_topic(&destination()).is_err());
            assert_eq!(
                server
                    .requests()
                    .iter()
                    .filter(|(name, _)| name == "deleteForumTopic")
                    .count(),
                1
            );
        }
    }

    #[test]
    fn clears_only_tracked_keyboard_and_accepts_already_cleared_receipt() {
        let server = Server::new(vec![
            identity(),
            sent(),
            sent(),
            Reply::json(
                400,
                json!({"ok":false,"error_code":400,"description":"Bad Request: message is not modified"}),
            ),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let mut menu = bot.render("Choose", Format::Question).unwrap().remove(0);
        menu.payload["reply_markup"] =
            json!({"inline_keyboard":[[{"text":"One","callback_data":"q:opaque"}]]});
        let id = bot.send_tracked(&destination(), &menu).unwrap();
        bot.clear_keyboard(&destination(), &id).unwrap();
        bot.clear_keyboard(&destination(), &id).unwrap();
        let requests = server.requests();
        assert_eq!(
            requests[2],
            (
                "editMessageReplyMarkup".into(),
                json!({
                    "chat_id":42,"message_id":8,"reply_markup":{"inline_keyboard":[]},
                })
            )
        );
        assert_eq!(requests[3], requests[2]);
    }

    #[test]
    fn messages_into_a_muted_agents_topic_arrive_without_a_sound() {
        let server = Server::new(vec![
            identity(),
            sent(),
            sent(),
            sent(),
            sent(),
            sent(),
            sent(),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let text = bot.render("Done.", Format::Markdown).unwrap().remove(0);
        bot.send(&destination(), &text).unwrap();
        bot.set_chats(&[super::super::Chat {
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
        bot.send(&destination(), &text).unwrap();
        bot.request_reply(&destination(), "Which one?").unwrap();
        let image = Image::from_bytes(png()).unwrap();
        bot.send_image(&destination(), &image, None).unwrap();
        // So does a quiet turn's message anywhere, while the router says so.
        bot.set_chats(&[]);
        bot.set_quiet(true);
        bot.send(&destination(), &text).unwrap();
        bot.set_quiet(false);
        bot.send(&destination(), &text).unwrap();
        let requests = server.requests();
        assert!(requests[1].1.get("disable_notification").is_none());
        assert_eq!(requests[2].1["disable_notification"], true);
        assert_eq!(requests[3].1["disable_notification"], true);
        assert_eq!(requests[5].1["disable_notification"], true);
        assert!(requests[6].1.get("disable_notification").is_none());
        let raw: Vec<_> = server.raw_requests.try_iter().collect();
        let body = String::from_utf8_lossy(&raw[4].2);
        assert!(
            body.contains("name=\"disable_notification\"\r\n\r\ntrue\r\n"),
            "{body}"
        );
    }

    #[test]
    fn tracked_send_receipt_pins_progress_edit_to_message_and_chat() {
        let server = Server::new(vec![identity(), sent(), sent()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let initial = bot
            .render_progress("> Considering **30°**.\n\n> Comparing.\n\nChecking.")
            .unwrap();
        let id = bot.send_tracked(&destination(), &initial).unwrap();
        assert_eq!(id, "8");
        let progress = bot
            .render_progress(
                "> Try **45°**.\n\n> Then verify.\n\nUse `1 mm`; [details](https://example.org).",
            )
            .unwrap();
        bot.edit(&destination(), &id, &progress).unwrap();
        let requests = server.requests();
        assert_eq!(requests[1].0, "sendMessage");
        assert_eq!(requests[1].1["chat_id"], 42);
        assert_eq!(requests[1].1["message_thread_id"], 7);
        assert_eq!(
            requests[1].1["text"],
            "Considering 30°.\n\nComparing.\n\nChecking."
        );
        assert_eq!(
            requests[1].1["entities"],
            json!([
                {"type":"blockquote","offset":0,"length":28},
                {"type":"bold","offset":12,"length":3}
            ])
        );
        assert_eq!(
            requests[2],
            (
                "editMessageText".to_owned(),
                json!({
                    "chat_id": 42,
                    "message_id": 8,
                    "text": "Try 45°.\n\nThen verify.\n\nUse 1 mm; details.",
                    "entities": [
                        {"type":"blockquote","offset":0,"length":22},
                        {"type":"bold","offset":4,"length":3},
                        {"type":"code","offset":28,"length":4},
                        {"type":"text_link","offset":34,"length":7,"url":"https://example.org"}
                    ],
                    "link_preview_options": {"is_disabled": true},
                })
            )
        );
    }

    #[test]
    fn tracked_sends_reject_malformed_or_misdirected_receipts() {
        for result in [
            json!(true),
            json!({"message_id": 0, "chat": {"id": 42}, "message_thread_id": 7}),
            json!({"message_id": "8", "chat": {"id": 42}, "message_thread_id": 7}),
            json!({"message_id": 8, "chat": {"id": 43}, "message_thread_id": 7}),
            json!({"message_id": 8, "chat": {"id": 42}, "message_thread_id": 9}),
            json!({"message_id": 8, "chat": {"id": 42}}),
        ] {
            let server = Server::new(vec![
                identity(),
                Reply::json(200, json!({"ok": true, "result": result})),
            ]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let progress = bot.render_progress("working").unwrap();
            let error = bot.send_tracked(&destination(), &progress).unwrap_err();
            assert!(error.to_string().contains("outcome may be uncertain"));
            assert_eq!(server.requests().len(), 2);
        }
    }

    #[test]
    fn edits_reject_wrong_message_chat_topic_and_nonmessage_receipts() {
        for result in [
            json!(true),
            json!({"message_id": 9, "chat": {"id": 42}, "message_thread_id": 7}),
            json!({"message_id": 8, "chat": {"id": 43}, "message_thread_id": 7}),
            json!({"message_id": 8, "chat": {"id": 42}, "message_thread_id": 9}),
            json!({"message_id": 8, "chat": {"id": 42}}),
        ] {
            let server = Server::new(vec![
                identity(),
                Reply::json(200, json!({"ok": true, "result": result})),
            ]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let progress = bot.render_progress("working").unwrap();
            let error = bot.edit(&destination(), "8", &progress).unwrap_err();
            assert!(error.to_string().contains("outcome may be uncertain"));
            let requests = server.requests();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[1].0, "editMessageText");
        }
    }

    #[test]
    fn edits_reject_unsafe_payloads_and_targets_before_network_mutation() {
        let server = Server::new(vec![identity()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let progress = bot.render_progress("working").unwrap();
        for id in ["0", "-1", "08", "+8", "8 ", "9223372036854775808"] {
            assert!(bot.edit(&destination(), id, &progress).is_err());
        }
        let mut forbidden = destination();
        forbidden.channel = "43".to_owned();
        assert!(bot.edit(&forbidden, "8", &progress).is_err());
        forbidden = destination();
        forbidden.thread = Some("07".to_owned());
        assert!(bot.edit(&forbidden, "8", &progress).is_err());
        for (key, value) in [
            ("chat_id", json!(43)),
            ("message_thread_id", json!(9)),
            ("message_id", json!(9)),
            ("parse_mode", json!("HTML")),
            ("reply_markup", json!({"inline_keyboard": []})),
            ("entities", json!("not an entity array")),
            ("link_preview_options", json!({"is_disabled": false})),
            ("text", json!("")),
            (
                "text",
                json!("\u{1f680}".repeat(rendering::MAX_UNITS / 2 + 1)),
            ),
        ] {
            let mut invalid = bot.render_progress("working").unwrap();
            invalid.payload[key] = value;
            assert!(bot.edit(&destination(), "8", &invalid).is_err());
        }
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn only_exact_not_modified_edit_responses_are_idempotent_success() {
        for description in [
            "Bad Request: message is not modified",
            "Bad Request: message is not modified: specified new message content and reply markup are exactly the same as a current content and reply markup of the message",
        ] {
            let server = Server::new(vec![
                identity(),
                Reply::json(
                    400,
                    json!({"ok": false, "error_code": 400, "description": description}),
                ),
            ]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let progress = bot.render_progress("working").unwrap();
            bot.edit(&destination(), "8", &progress).unwrap();
            let requests = server.requests();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[1].0, "editMessageText");
        }
        for (status, code, description) in [
            (
                400,
                400,
                "Bad Request: message is not modified; other error",
            ),
            (500, 400, "Bad Request: message is not modified"),
            (400, 403, "Bad Request: message is not modified"),
        ] {
            let server = Server::new(vec![
                identity(),
                Reply::json(
                    status,
                    json!({"ok": false, "error_code": code, "description": description}),
                ),
            ]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let progress = bot.render_progress("working").unwrap();
            assert!(bot.edit(&destination(), "8", &progress).is_err());
            assert_eq!(server.requests().len(), 2);
        }
        let server = Server::new(vec![
            identity(),
            Reply::json(
                400,
                json!({"ok": false, "error_code": 400, "description": "Bad Request: message is not modified"}),
            ),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let progress = bot.render_progress("working").unwrap();
        assert!(bot.send_tracked(&destination(), &progress).is_err());
        assert_eq!(server.requests().len(), 2);
    }

    #[test]
    fn uncertain_edits_are_redacted_and_never_replayed_or_sent_as_new() {
        let marker = "private-progress-and-untrusted-response";
        let disconnected = Reply {
            disconnect: true,
            ..sent()
        };
        let malformed = Reply {
            body: format!("<html>{marker}</html>").into_bytes(),
            ..sent()
        };
        for reply in [
            disconnected,
            malformed,
            Reply::json(500, json!({"ok": false, "description": marker})),
            Reply::json(200, json!({"ok": true, "result": null})),
        ] {
            let server = Server::new(vec![identity(), reply]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let progress = bot.render_progress(marker).unwrap();
            let error = format!(
                "{:#}",
                bot.edit(&destination(), "8", &progress).unwrap_err()
            );
            assert!(error.contains("outcome may be uncertain"));
            assert!(!error.contains(marker));
            assert!(!error.contains(&test_token()));
            assert!(!error.contains("http"));
            let requests = server.requests();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[1].0, "editMessageText");
        }
    }

    #[test]
    fn uncertain_sends_never_retry_and_never_expose_response_data() {
        let marker = "untrusted-response-and-private-prompt";
        let mut disconnected = Reply::json(200, json!({}));
        disconnected.disconnect = true;
        let malformed = Reply {
            body: format!("<html>{marker}</html>").into_bytes(),
            ..Reply::json(200, json!({}))
        };
        let oversized = Reply {
            body: vec![b'x'; MAX_RESPONSE as usize + 1],
            ..Reply::json(200, json!({}))
        };
        for reply in [
            Reply::json(500, json!({"ok": false, "description": marker})),
            Reply::json(200, json!({"ok": true, "result": {}})),
            malformed,
            disconnected,
            oversized,
        ] {
            let server = Server::new(vec![identity(), reply]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let rendered = bot.render(marker, Format::Plain).unwrap().remove(0);
            let error = format!("{:#}", bot.send(&destination(), &rendered).unwrap_err());
            assert!(!error.contains(marker));
            assert!(!error.contains(&test_token()));
            assert!(!error.contains("http"));
            assert_eq!(server.requests().len(), 2);
        }
    }

    #[test]
    fn uncertain_topic_creation_does_not_duplicate_topics() {
        for reply in [
            Reply::json(500, json!({"ok": false})),
            Reply::json(200, json!({"ok": true, "result": {}})),
        ] {
            let server = Server::new(vec![identity(), reply]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            assert!(bot.create("topic", None).is_err());
            assert_eq!(
                server
                    .requests()
                    .iter()
                    .filter(|request| request.0 == "createForumTopic")
                    .count(),
                1
            );
        }
    }

    #[test]
    fn explicit_rate_limit_retries_once_and_shutdown_prevents_retry() {
        let limited = || {
            Reply::json(
                429,
                json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 0}}),
            )
        };
        let server = Server::new(vec![identity(), limited(), sent()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let rendered = bot.render("message", Format::Plain).unwrap().remove(0);
        bot.send(&destination(), &rendered).unwrap();
        let requests = server.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[1], requests[2]);

        let stop = Arc::new(AtomicBool::new(false));
        let mut response = limited();
        response.stop = Some(stop.clone());
        let server = Server::new(vec![identity(), response]);
        let mut bot = server.connect(stop);
        assert!(bot.send(&destination(), &rendered).is_err());
        assert_eq!(server.requests().len(), 2);
    }

    #[test]
    fn repeated_or_long_rate_limits_do_not_loop_or_sleep_unboundedly() {
        let limited = |delay| {
            Reply::json(
                429,
                json!({"ok": false, "error_code": 429, "parameters": {"retry_after": delay}}),
            )
        };
        let server = Server::new(vec![identity(), limited(0), limited(0)]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        assert!(bot.create("topic", None).is_err());
        assert_eq!(server.requests().len(), 3);
        let server = Server::new(vec![identity(), limited(60)]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let start = Instant::now();
        assert!(bot.create("topic", None).is_err());
        // Obeyed, the rate limit would sleep 60 s.
        assert!(start.elapsed() < Duration::from_secs(10));
        assert_eq!(server.requests().len(), 2);
    }

    #[test]
    fn explicit_refusals_are_distinguished_from_uncertain_outcomes() {
        let refused = |error: &anyhow::Error| {
            error
                .downcast_ref::<crate::Refused>()
                .map(|refused| refused.retry_after)
        };
        let server = Server::new(vec![
            identity(),
            Reply::json(
                429,
                json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 60}}),
            ),
            Reply::json(
                400,
                json!({"ok": false, "error_code": 400, "description": "Bad Request: IMAGE_PROCESS_FAILED\n"}),
            ),
            Reply::json(502, json!({"ok": false, "error_code": 502})),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let rendered = bot.render("message", Format::Plain).unwrap().remove(0);
        let error = bot.send(&destination(), &rendered).unwrap_err();
        assert_eq!(refused(&error), Some(Some(Duration::from_secs(60))));
        let error = bot.send(&destination(), &rendered).unwrap_err();
        assert_eq!(refused(&error), Some(None));
        let line = crate::diagnostic(&error);
        assert!(line.contains("IMAGE_PROCESS_FAILED") && !line.contains('\n'));
        let error = bot.send(&destination(), &rendered).unwrap_err();
        assert_eq!(refused(&error), None);
        assert_eq!(server.requests().len(), 4);
    }

    #[test]
    fn stalled_http_response_obeys_total_deadline() {
        let reply = Reply {
            delay: Duration::from_secs(30),
            ..sent()
        };
        let server = Server::new(vec![identity(), reply]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        bot.request_timeout = Duration::from_millis(500);
        let rendered = bot.render("message", Format::Plain).unwrap().remove(0);
        let start = Instant::now();
        assert!(bot.send(&destination(), &rendered).is_err());
        assert!(start.elapsed() < Duration::from_secs(10));
        assert_eq!(server.requests().len(), 2);
    }

    #[test]
    fn mismatched_bot_identity_and_negative_offsets_fail_closed() {
        let server = Server::new(vec![Reply::json(
            200,
            json!({"ok": true, "result": {"id": 999, "is_bot": true, "has_topics_enabled": true}}),
        )]);
        assert!(
            Telegram::connect_for_test(
                &settings(),
                Arc::new(AtomicBool::new(false)),
                &server.endpoint,
                &test_token()
            )
            .is_err()
        );
        let server = Server::new(vec![identity()]);
        let stop = Arc::new(AtomicBool::new(false));
        let mut bot = server.connect(stop.clone());
        assert!(bot.poll(Some(-1), &[], &[]).is_err());
        stop.store(true, Ordering::Relaxed);
        assert!(bot.create("topic", None).is_err());
        assert_eq!(server.requests().len(), 1);
    }

    fn png() -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
            .unwrap()
    }

    fn photo_size(id: &str, width: u64, height: u64) -> Value {
        json!({"file_id": id, "file_unique_id": "unique", "file_size": png().len(), "width": width, "height": height})
    }

    fn photo_message() -> Value {
        let mut message = message();
        message.as_object_mut().unwrap().remove("text");
        // Largest actual PhotoSize need not be the last entry.
        message["photo"] = json!([
            photo_size("thumbnail", 32, 32),
            photo_size("original", 640, 480),
            photo_size("preview", 64, 64)
        ]);
        message
    }

    fn file_info(path: &str) -> Value {
        json!({"file_id": "original", "file_unique_id": "unique", "file_size": png().len(), "file_path": path})
    }

    fn file_reply(info: Value) -> Reply {
        Reply::json(200, json!({"ok": true, "result": info}))
    }

    fn photo() -> RemotePhoto {
        remote_photo(&file_info("photos/image.png")).unwrap()
    }

    fn callback_query() -> Value {
        let mut message = message();
        message["from"] = json!({"id": 123, "is_bot": true});
        message["reply_markup"] =
            json!({"inline_keyboard": [[{"text": "Choose", "callback_data": "opaque"}]]});
        json!({"id": "query", "from": {"id": 42, "is_bot": false}, "message": message, "chat_instance": "instance", "data": "opaque"})
    }

    fn wav() -> Vec<u8> {
        let length = 24_000_u32 * 2;
        let mut bytes = Vec::with_capacity(length as usize + 44);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(length + 36).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&1_u16.to_le_bytes());
        bytes.extend_from_slice(&24_000_u32.to_le_bytes());
        bytes.extend_from_slice(&48_000_u32.to_le_bytes());
        bytes.extend_from_slice(&2_u16.to_le_bytes());
        bytes.extend_from_slice(&16_u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&length.to_le_bytes());
        bytes.resize(length as usize + 44, 0);
        bytes
    }

    fn voice_message() -> Value {
        let mut message = message();
        message.as_object_mut().unwrap().remove("text");
        message["voice"] = json!({
            "file_id": "voice-file", "file_unique_id": "voice-unique",
            "duration": 1, "mime_type": "audio/ogg", "file_size": 1024
        });
        message
    }

    fn document_message() -> Value {
        let mut message = message();
        message.as_object_mut().unwrap().remove("text");
        message["document"] = json!({
            "file_id": "original", "file_unique_id": "unique",
            "file_name": "../../$(touch forbidden)\nreport.PDF",
            "mime_type": "application/x-unknown\r\nuntrusted",
            "thumbnail": {"file_id": "never-download-this"}
        });
        message["caption"] = json!("Original\n\"quoted\" caption");
        message
    }

    #[test]
    fn album_identity_survives_bad_media_but_not_author_or_topic_forgery() {
        for bad in ["file", "date", "message-id", "reply", "author", "topic"] {
            let mut message = document_message();
            message["media_group_id"] = json!("album-1");
            match bad {
                "file" => message["document"]["file_id"] = json!(""),
                "date" => message["date"] = json!(0),
                "message-id" => message["message_id"] = json!(0),
                "reply" => message["reply_to_message"] = json!({"document": {}, "from":{"id":43}}),
                "author" => message["from"]["id"] = json!(43),
                "topic" => message["message_thread_id"] = json!(-1),
                _ => unreachable!(),
            }
            let incoming =
                decode_update(&json!({"update_id":1,"message":message}), 42, "123").unwrap();
            if matches!(bad, "author" | "topic") {
                assert!(!incoming.authorized);
                assert!(incoming.media_group_id.is_none());
            } else {
                assert!(incoming.authorized);
                assert!(incoming.album_invalid);
                assert_eq!(incoming.media_group_id.as_deref(), Some("album-1"));
            }
        }
    }

    #[test]
    fn documents_preserve_untrusted_metadata_and_accept_size_boundaries() {
        for size in [None, Some(0), Some(MAX_DOCUMENT_BYTES as u64)] {
            let mut message = document_message();
            if let Some(size) = size {
                message["document"]["file_size"] = json!(size);
            }
            let incoming =
                decode_update(&json!({"update_id":1,"message":message}), 42, "123").unwrap();
            assert!(incoming.authorized);
            assert_eq!(incoming.message_id.as_deref(), Some("8"));
            assert_eq!(
                incoming.text.as_deref(),
                Some("Original\n\"quoted\" caption")
            );
            assert!(incoming.photo.is_none());
            let document = incoming.document.unwrap();
            assert_eq!(document.id, "original");
            assert_eq!(document.unique_id, "unique");
            assert_eq!(document.size, size);
            assert_eq!(
                document.file_name.as_deref(),
                Some("../../$(touch forbidden)\nreport.PDF")
            );
            assert_eq!(
                document.mime_type.as_deref(),
                Some("application/x-unknown\r\nuntrusted")
            );
        }
        for (key, value) in [
            ("file_size", json!(MAX_DOCUMENT_BYTES + 1)),
            ("file_size", json!(-1)),
            ("file_size", Value::Null),
            ("file_id", json!("bad\nid")),
            ("file_unique_id", json!("")),
            ("file_name", json!(42)),
            ("mime_type", json!([])),
        ] {
            let mut message = document_message();
            message["document"][key] = value;
            let incoming =
                decode_update(&json!({"update_id":1,"message":message}), 42, "123").unwrap();
            assert!(!incoming.authorized, "{key}");
            assert!(incoming.document.is_none() && incoming.text.is_none());
        }
        let mut message = document_message();
        message["document"]
            .as_object_mut()
            .unwrap()
            .remove("mime_type");
        message["document"]
            .as_object_mut()
            .unwrap()
            .remove("file_name");
        let incoming = decode_update(&json!({"update_id":1,"message":message}), 42, "123").unwrap();
        let document = incoming.document.unwrap();
        assert!(document.file_name.is_none() && document.mime_type.is_none());
    }

    #[test]
    fn document_replies_preserve_caption_with_mixed_media_and_reject_foreign_context() {
        for author in [
            json!({"id":42,"is_bot":false}),
            json!({"id":123,"is_bot":true}),
        ] {
            for mut current in [
                message(),
                photo_message(),
                voice_message(),
                document_message(),
            ] {
                let mut original = document_message();
                original["from"] = author.clone();
                current["reply_to_message"] = original;
                let incoming =
                    decode_update(&json!({"update_id":1,"message":current}), 42, "123").unwrap();
                assert!(incoming.authorized);
                let reply = incoming.reply_document.unwrap();
                assert_eq!(reply.document.id, "original");
                assert_eq!(
                    reply.caption.as_deref(),
                    Some("Original\n\"quoted\" caption")
                );
            }
        }
        for boundary in [
            "owner", "bot", "chat", "topic", "size", "identity", "caption",
        ] {
            let mut original = document_message();
            match boundary {
                "owner" => original["from"]["id"] = json!(43),
                "bot" => original["from"] = json!({"id":999,"is_bot":true}),
                "chat" => original["chat"]["id"] = json!(43),
                "topic" => original["message_thread_id"] = json!(9),
                "size" => original["document"]["file_size"] = json!(MAX_DOCUMENT_BYTES + 1),
                "identity" => original["document"]["file_unique_id"] = json!(""),
                "caption" => original["caption"] = json!(false),
                _ => unreachable!(),
            }
            let mut current = document_message();
            current["reply_to_message"] = original;
            let incoming =
                decode_update(&json!({"update_id":1,"message":current}), 42, "123").unwrap();
            assert!(!incoming.authorized, "{boundary}");
            assert!(incoming.document.is_none() && incoming.text.is_none());
        }
    }

    #[test]
    fn document_downloads_preserve_original_bytes_empty_files_and_exact_limit() {
        for bytes in [
            Vec::new(),
            b"PK\0\xff\nraw archive bytes".to_vec(),
            vec![0xa5; MAX_DOCUMENT_BYTES],
        ] {
            let mut info = file_info("documents/original.bin");
            info.as_object_mut().unwrap().remove("file_size");
            // Telegram may rotate file_id; stable unique identity must still match.
            info["file_id"] = json!("rotated-file");
            let server = Server::new(vec![
                identity(),
                file_reply(info),
                Reply::bytes(bytes.clone()),
            ]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let document = remote_document(&document_message()["document"]).unwrap();
            assert_eq!(bot.download_document(&document).unwrap(), bytes);
        }
    }

    #[test]
    fn document_download_rejects_mismatch_declared_and_actual_oversize() {
        let document = remote_document(&document_message()["document"]).unwrap();
        let server = Server::new(vec![identity()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let mut oversized = document.clone();
        oversized.size = Some(MAX_DOCUMENT_BYTES as u64 + 1);
        assert!(bot.download_document(&oversized).is_err());
        assert_eq!(server.requests().len(), 1);
        for (key, value) in [
            ("file_unique_id", json!("foreign")),
            ("file_id", json!("bad\nid")),
            ("file_size", json!(MAX_DOCUMENT_BYTES + 1)),
            ("file_path", json!("../escape")),
        ] {
            let mut info = file_info("documents/original.bin");
            info[key] = value;
            let server = Server::new(vec![identity(), file_reply(info)]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let error = bot.download_document(&document).unwrap_err().to_string();
            assert!(!error.contains(&test_token()) && !error.contains("http"));
            assert_eq!(server.requests().len(), 2);
        }
        for chunked in [false, true] {
            let mut info = file_info("documents/original.bin");
            info.as_object_mut().unwrap().remove("file_size");
            let server = Server::new(vec![
                identity(),
                file_reply(info),
                Reply {
                    chunked,
                    ..Reply::bytes(vec![0; MAX_DOCUMENT_BYTES + 1])
                },
            ]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            assert!(bot.download_document(&document).is_err());
            assert_eq!(server.requests().len(), 3);
        }
    }

    fn voice() -> RemoteVoice {
        remote_voice(&voice_message()["voice"]).unwrap()
    }

    #[test]
    fn photo_reply_retains_owner_image_and_caption_separately_from_new_text() {
        let mut original = photo_message();
        original["caption"] = json!("Original image description");
        let mut reply = message();
        reply["text"] = json!("Explain the highlighted part.");
        reply["reply_to_message"] = original;
        let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
        assert!(incoming.authorized);
        assert_eq!(
            incoming.text.as_deref(),
            Some("Explain the highlighted part.")
        );
        let referenced = incoming.reply_photo.unwrap();
        assert_eq!(referenced.photo.id, "original");
        assert_eq!(referenced.photo.unique_id, "unique");
        assert_eq!(
            referenced.caption.as_deref(),
            Some("Original image description")
        );
        assert!(incoming.photo.is_none() && incoming.reply_voice.is_none());
        assert!(incoming.reply_to.is_none());
    }

    #[test]
    fn photo_reply_retains_this_bots_image_and_a_distinct_new_image() {
        let mut original = photo_message();
        original["from"] = json!({"id":123,"is_bot":true});
        original["caption"] = json!("Generated image");
        original["reply_markup"] = json!({"inline_keyboard":[]});
        let mut reply = photo_message();
        reply["photo"][1]["file_id"] = json!("new-image");
        reply["caption"] = json!("Compare these images.");
        reply["reply_to_message"] = original;
        let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
        assert!(incoming.authorized);
        assert_eq!(incoming.text.as_deref(), Some("Compare these images."));
        assert_eq!(incoming.photo.unwrap().id, "new-image");
        let referenced = incoming.reply_photo.unwrap();
        assert_eq!(referenced.photo.id, "original");
        assert_eq!(referenced.caption.as_deref(), Some("Generated image"));
        assert!(incoming.reply_to.is_none());
    }

    #[test]
    fn photo_replies_accept_supported_image_documents_and_absent_captions() {
        for mime in ["image/jpeg", "image/png", "image/webp"] {
            let mut original = message();
            original.as_object_mut().unwrap().remove("text");
            original["document"] = file_info("documents/image");
            original["document"]["mime_type"] = json!(mime);
            original["document"]["thumbnail"] = photo_size("not-the-image", 64, 64);
            original["caption"] = json!("Document description");
            let mut reply = message();
            reply["reply_to_message"] = original;
            let incoming =
                decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
            assert!(incoming.authorized, "{mime}");
            let referenced = incoming.reply_photo.unwrap();
            assert_eq!(referenced.photo.id, "original", "{mime}");
            assert_eq!(referenced.caption.as_deref(), Some("Document description"));
            assert_eq!(incoming.text.as_deref(), Some("owner request"));
        }
        let mut reply = message();
        reply.as_object_mut().unwrap().remove("message_thread_id");
        let mut original = photo_message();
        original
            .as_object_mut()
            .unwrap()
            .remove("message_thread_id");
        reply["reply_to_message"] = original;
        let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
        assert!(incoming.authorized);
        assert!(incoming.reply_photo.unwrap().caption.is_none());
    }

    #[test]
    fn photo_reply_rejects_foreign_or_malformed_context_without_new_input_fallback() {
        for boundary in [
            "sender",
            "foreign_bot",
            "owner_bot",
            "bot_nonbot",
            "chat",
            "chat_type",
            "topic",
            "missing_topic",
            "message_id",
            "date",
            "edited",
            "service",
            "mixed_text",
            "mixed_voice",
            "mixed_document",
            "null_photo",
            "empty_photo",
            "dimensions",
            "file_id",
            "unique_id",
            "size",
            "caption_type",
            "caption_size",
            "null_document",
        ] {
            let mut original = photo_message();
            match boundary {
                "sender" => original["from"]["id"] = json!(43),
                "foreign_bot" => original["from"] = json!({"id":999,"is_bot":true}),
                "owner_bot" => original["from"]["is_bot"] = json!(true),
                "bot_nonbot" => original["from"] = json!({"id":123,"is_bot":false}),
                "chat" => original["chat"]["id"] = json!(43),
                "chat_type" => original["chat"]["type"] = json!("supergroup"),
                "topic" => original["message_thread_id"] = json!(99),
                "missing_topic" => {
                    original
                        .as_object_mut()
                        .unwrap()
                        .remove("message_thread_id");
                }
                "message_id" => original["message_id"] = json!(0),
                "date" => original["date"] = json!(0),
                "edited" => original["edit_date"] = json!(123),
                "service" => original["forum_topic_created"] = json!({"name":"topic"}),
                "mixed_text" => original["text"] = json!("Ambiguous image"),
                "mixed_voice" => original["voice"] = voice_message()["voice"].clone(),
                "mixed_document" => original["document"] = file_info("documents/image"),
                "null_photo" => original["photo"] = Value::Null,
                "empty_photo" => original["photo"] = json!([]),
                "dimensions" => original["photo"][1]["width"] = json!(0),
                "file_id" => original["photo"][1]["file_id"] = json!(""),
                "unique_id" => original["photo"][1]["file_unique_id"] = json!(""),
                "size" => original["photo"][1]["file_size"] = json!(MAX_IMAGE_BYTES + 1),
                "caption_type" => original["caption"] = json!(42),
                "caption_size" => original["caption"] = json!("x".repeat(1025)),
                "null_document" => {
                    original.as_object_mut().unwrap().remove("photo");
                    original["document"] = Value::Null;
                }
                _ => unreachable!(),
            }
            let mut reply = photo_message();
            reply["caption"] = json!("Must not submit this image or caption alone.");
            reply["reply_to_message"] = original;
            let incoming =
                decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
            assert!(!incoming.authorized, "{boundary}");
            assert!(incoming.reply_photo.is_none(), "{boundary}");
            assert!(
                incoming.photo.is_none() && incoming.text.is_none(),
                "{boundary}"
            );
        }
    }

    #[test]
    fn nested_photo_context_cannot_authorize_outer_input_or_supply_indirect_media() {
        for boundary in ["sender", "bot", "chat", "missing_content", "service"] {
            let mut reply = message();
            reply["reply_to_message"] = photo_message();
            match boundary {
                "sender" => reply["from"]["id"] = json!(43),
                "bot" => reply["from"]["is_bot"] = json!(true),
                "chat" => reply["chat"]["id"] = json!(43),
                "missing_content" => {
                    reply.as_object_mut().unwrap().remove("text");
                }
                "service" => reply["forum_topic_created"] = json!({"name":"topic"}),
                _ => unreachable!(),
            }
            let incoming =
                decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
            assert!(!incoming.authorized, "{boundary}");
            assert!(
                incoming.reply_photo.is_none() && incoming.text.is_none(),
                "{boundary}"
            );
        }
        let mut reply = message();
        reply["reply_to_message"] = message();
        reply["reply_to_message"]["reply_to_message"] = photo_message();
        let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
        assert!(incoming.authorized);
        assert_eq!(incoming.text.as_deref(), Some("owner request"));
        assert!(incoming.reply_photo.is_none());
    }

    #[test]
    fn image_question_replies_preserve_question_identity_for_stale_reply_guards() {
        let mut question = photo_message();
        question["from"] = json!({"id":123,"is_bot":true});
        question["reply_markup"] =
            json!({"inline_keyboard":[[{"text":"One","callback_data":"q:nonce"}]]});
        let mut reply = message();
        reply["reply_to_message"] = question;
        let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
        assert!(incoming.authorized);
        assert_eq!(incoming.reply_to.as_deref(), Some("8"));
        assert_eq!(incoming.reply_photo.unwrap().photo.id, "original");
    }

    #[test]
    fn voice_reply_retains_the_referenced_note_separately_from_new_text() {
        let mut reply = message();
        reply["message_id"] = json!(2);
        reply["text"] = json!("Explain this recording.");
        reply["reply_to_message"] = voice_message();
        let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
        assert!(incoming.authorized);
        assert_eq!(incoming.text.as_deref(), Some("Explain this recording."));
        assert_eq!(
            incoming.reply_voice.as_ref().map(|voice| voice.id.as_str()),
            Some("voice-file")
        );
        assert!(incoming.voice.is_none());
        assert!(incoming.reply_to.is_none());
    }

    #[test]
    fn forwarded_voice_and_its_reply_keep_audio_without_trusting_forward_author() {
        let mut forwarded = voice_message();
        forwarded["forward_origin"] =
            json!({"type":"user","date":123,"sender_user":{"id":99,"is_bot":false}});
        forwarded["forward_from"] = json!({"id":99,"is_bot":false});
        forwarded["forward_date"] = json!(123);
        let mut created = message();
        created.as_object_mut().unwrap().remove("text");
        created["forum_topic_created"] = json!({"name":"Owned topic","icon_color":1});
        forwarded["reply_to_message"] = created;
        let incoming =
            decode_update(&json!({"update_id":1,"message":forwarded}), 42, "123").unwrap();
        assert!(incoming.authorized);
        assert_eq!(incoming.voice.unwrap().id, "voice-file");

        let mut reply = message();
        reply["text"] = json!(".");
        reply["reply_to_message"] = forwarded.clone();
        let incoming = decode_update(&json!({"update_id":2,"message":reply}), 42, "123").unwrap();
        assert!(incoming.authorized);
        assert_eq!(incoming.reply_voice.unwrap().id, "voice-file");
        assert_eq!(incoming.text.as_deref(), Some("."));

        forwarded["from"]["id"] = json!(99);
        forwarded["forward_from"]["id"] = json!(42);
        forwarded["forward_origin"]["sender_user"]["id"] = json!(42);
        let incoming =
            decode_update(&json!({"update_id":3,"message":forwarded}), 42, "123").unwrap();
        assert!(!incoming.authorized);
        assert!(incoming.voice.is_none());
        reply["reply_to_message"] = forwarded;
        let incoming = decode_update(&json!({"update_id":4,"message":reply}), 42, "123").unwrap();
        assert!(!incoming.authorized);
        assert!(incoming.reply_voice.is_none() && incoming.text.is_none());
    }

    #[test]
    fn voice_reply_rejects_foreign_context_and_malformed_audio_without_text_fallback() {
        for boundary in [
            "sender", "bot", "chat", "topic", "mixed", "duration", "edited",
        ] {
            let mut original = voice_message();
            match boundary {
                "sender" => original["from"]["id"] = json!(43),
                "bot" => original["from"]["is_bot"] = json!(true),
                "chat" => original["chat"]["id"] = json!(43),
                "topic" => original["message_thread_id"] = json!(99),
                "mixed" => original["text"] = json!("Not an audio-only note"),
                "duration" => original["voice"]["duration"] = json!(0),
                "edited" => original["edit_date"] = json!(123),
                _ => unreachable!(),
            }
            let mut reply = message();
            reply["reply_to_message"] = original;
            let incoming =
                decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
            assert!(!incoming.authorized, "{boundary}");
            assert!(incoming.reply_voice.is_none(), "{boundary}");
            assert!(incoming.text.is_none(), "{boundary}");
        }
    }

    #[test]
    fn text_replies_carry_the_replied_to_text_or_the_owners_selection() {
        const ORIGINAL: &str = "Opening a chat isn't as snappy as I'd like it to be";
        let decode =
            |message: Value| decode_update(&json!({"update_id":1,"message":message}), 42, "123");
        let mut original = message();
        original["message_id"] = json!(5);
        original["text"] = json!(ORIGINAL);
        original["edit_date"] = json!(3);
        let mut reply = message();
        reply["text"] = json!("Did you see this?");
        reply["reply_to_message"] = original.clone();
        let incoming = decode(reply.clone()).unwrap();
        assert!(incoming.authorized && incoming.reply_to.is_none());
        assert_eq!(incoming.text.as_deref(), Some("Did you see this?"));
        let quoted = incoming.reply_text.unwrap();
        assert_eq!((quoted.text.as_str(), quoted.owner), (ORIGINAL, true));
        // Only the part the owner selected, when it is part of the message.
        reply["quote"] = json!({"text": "snappy", "position": 26, "is_manual": true});
        assert_eq!(
            decode(reply.clone()).unwrap().reply_text.unwrap().text,
            "snappy"
        );
        reply["quote"]["text"] = json!("not in the message");
        assert_eq!(decode(reply).unwrap().reply_text.unwrap().text, ORIGINAL);

        let mut answer = message();
        answer["from"] = json!({"id":123,"is_bot":true});
        answer["text"] = json!("Chats now open from a cached snapshot.");
        answer["reply_markup"] =
            json!({"inline_keyboard":[[{"text":"Stop","callback_data":"s:nonce:stop"}]]});
        let mut reply = message();
        reply["reply_to_message"] = answer;
        let incoming = decode(reply).unwrap();
        assert!(incoming.authorized && incoming.reply_to.is_none());
        let quoted = incoming.reply_text.unwrap();
        assert_eq!(
            (quoted.text.as_str(), quoted.owner),
            ("Chats now open from a cached snapshot.", false)
        );

        // A voice note replying to text carries the text as well.
        let mut voice = voice_message();
        voice["reply_to_message"] = original.clone();
        let incoming = decode(voice).unwrap();
        assert!(incoming.authorized && incoming.voice.is_some());
        assert_eq!(incoming.reply_text.unwrap().text, ORIGINAL);

        // A topic's service root is no reply at all.
        let mut created = message();
        created.as_object_mut().unwrap().remove("text");
        created["message_id"] = json!(7);
        created["forum_topic_created"] = json!({"name":"Owned topic","icon_color":1});
        let mut reply = message();
        reply["reply_to_message"] = created;
        let incoming = decode(reply).unwrap();
        assert!(incoming.authorized && incoming.reply_text.is_none());

        // Foreign or malformed context fails closed rather than going out bare.
        for boundary in ["sender", "bot", "chat", "topic", "id", "date"] {
            let mut foreign = original.clone();
            match boundary {
                "sender" => foreign["from"]["id"] = json!(43),
                "bot" => foreign["from"] = json!({"id":124,"is_bot":true}),
                "chat" => foreign["chat"]["id"] = json!(43),
                "topic" => foreign["message_thread_id"] = json!(99),
                "id" => foreign["message_id"] = json!(0),
                "date" => {
                    foreign.as_object_mut().unwrap().remove("date");
                }
                _ => unreachable!(),
            }
            let mut reply = message();
            reply["reply_to_message"] = foreign;
            let incoming = decode(reply).unwrap();
            assert!(!incoming.authorized, "{boundary}");
            assert!(
                incoming.text.is_none() && incoming.reply_text.is_none(),
                "{boundary}"
            );
        }
    }

    fn voice_file_info() -> Value {
        json!({
            "file_id": "rotated-voice-file", "file_unique_id": "voice-unique",
            "file_size": wav().len(), "file_path": "voice/note.wav"
        })
    }

    #[test]
    fn polling_accepts_native_owner_voice_without_interpreting_content() {
        let mut unspecified = voice_message();
        unspecified["voice"]
            .as_object_mut()
            .unwrap()
            .remove("mime_type");
        unspecified["voice"]
            .as_object_mut()
            .unwrap()
            .remove("file_size");
        // Longer and larger than anything Muxscope transcribes or fetches:
        // still received, for the router to cut or tell.
        let mut bounded = voice_message();
        bounded["voice"]["duration"] = json!(25 * 60);
        bounded["voice"]["file_size"] = json!(MAX_VOICE_DOWNLOAD + 1);
        let mut root = voice_message();
        root.as_object_mut().unwrap().remove("message_thread_id");
        let server = Server::new(vec![
            identity(),
            Reply::json(
                200,
                json!({"ok": true, "result": [
                    {"update_id": 10, "message": voice_message()},
                    {"update_id": 11, "message": unspecified},
                    {"update_id": 12, "message": bounded},
                    {"update_id": 13, "message": root}
                ]}),
            ),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let updates = bot.poll(None, &[], &[]).unwrap();
        assert_eq!(updates.len(), 4);
        for incoming in &updates {
            assert!(incoming.authorized);
            assert_eq!(incoming.destination.channel, "42");
            assert!(incoming.text.is_none());
            assert!(incoming.photo.is_none());
            assert!(incoming.callback.is_none());
            assert_eq!(incoming.voice.as_ref().unwrap().id, "voice-file");
            assert_eq!(incoming.voice.as_ref().unwrap().unique_id, "voice-unique");
        }
        assert_eq!(updates[0].destination, destination());
        assert_eq!(updates[0].voice.as_ref().unwrap().duration, 1);
        assert_eq!(updates[0].voice.as_ref().unwrap().size, Some(1024));
        assert_eq!(updates[1].voice.as_ref().unwrap().size, None);
        assert_eq!(updates[2].voice.as_ref().unwrap().duration, 25 * 60);
        assert_eq!(
            updates[2].voice.as_ref().unwrap().size,
            Some(MAX_VOICE_DOWNLOAD as u64 + 1)
        );
        assert!(updates[3].destination.thread.is_none());
    }

    #[test]
    fn voice_authorization_and_mixed_payloads_fail_closed() {
        let mut variants = Vec::new();
        for (key, value) in [
            ("text", json!("/approve")),
            ("photo", json!([photo_size("photo", 1, 1)])),
            (
                "document",
                json!({"file_id": "document", "mime_type": "image/png"}),
            ),
            ("caption", json!("/approve")),
            ("entities", json!([])),
            ("caption_entities", json!([])),
            ("callback_query", callback_query()),
            ("forum_topic_created", json!({"name": "service"})),
            ("sender_chat", json!({"id": 42})),
            ("reply_markup", json!({"inline_keyboard": []})),
            ("edit_date", json!(2)),
            ("message_thread_id", json!(0)),
        ] {
            let mut message = voice_message();
            message[key] = value;
            variants.push(message);
        }
        for (field, key, value) in [
            ("from", "id", json!(43)),
            ("from", "is_bot", json!(true)),
            ("chat", "id", json!(43)),
            ("chat", "type", json!("supergroup")),
        ] {
            let mut message = voice_message();
            message[field][key] = value;
            variants.push(message);
        }
        let mut malformed_with_command = message();
        malformed_with_command["text"] = json!("/approve");
        malformed_with_command["voice"] = Value::Null;
        variants.push(malformed_with_command);
        let mut updates: Vec<_> = variants
            .into_iter()
            .map(|message| json!({"update_id": 1, "message": message}))
            .collect();
        let mut callback = callback_query();
        callback["message"] = voice_message();
        callback["message"]["from"] = json!({"id": 123, "is_bot": true});
        updates.push(json!({"update_id": 1, "callback_query": callback}));
        updates.push(
            json!({"update_id": 1, "message": voice_message(), "callback_query": callback_query()}),
        );
        for update in updates {
            let incoming = decode_update(&update, 42, "123").unwrap();
            assert!(!incoming.authorized, "{update}");
            assert!(
                incoming.text.is_none()
                    && incoming.voice.is_none()
                    && incoming.photo.is_none()
                    && incoming.callback.is_none()
            );
        }
    }

    #[test]
    fn voice_metadata_rejects_invalid_identifiers_types_and_bounds() {
        for (key, value) in [
            ("file_id", json!("")),
            ("file_id", json!("x".repeat(MAX_FILE_ID + 1))),
            ("file_unique_id", json!("foreign\nid")),
            ("file_unique_id", Value::Null),
            ("duration", json!(0)),
            ("duration", json!(-1)),
            ("duration", json!(1.5)),
            ("duration", json!(u64::from(u32::MAX) + 1)),
            ("file_size", json!(MAX_VOICE_REFERENCE + 1)),
            ("file_size", json!(-1)),
            ("file_size", json!("1024")),
            ("mime_type", json!("image/png")),
            ("mime_type", Value::Null),
            ("extra", json!("untrusted")),
        ] {
            let mut message = voice_message();
            message["voice"][key] = value;
            let incoming =
                decode_update(&json!({"update_id": 1, "message": message}), 42, "123").unwrap();
            assert!(!incoming.authorized && incoming.voice.is_none() && incoming.text.is_none());
        }
    }

    #[test]
    fn voice_downloads_pin_unique_identity_and_reject_non_audio() {
        let server = Server::new(vec![
            identity(),
            file_reply(voice_file_info()),
            Reply::bytes(wav()),
            file_reply(voice_file_info()),
            Reply::bytes(b"/approve".to_vec()),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        bot.download_voice(&voice()).unwrap();
        assert!(bot.download_voice(&voice()).is_err());
        let requests = server.requests();
        assert_eq!(
            requests[1],
            ("getFile".to_owned(), json!({"file_id": "voice-file"}))
        );
        let raw: Vec<_> = server.raw_requests.try_iter().collect();
        assert_eq!(
            raw[2].0,
            format!("/file/bot{}/voice/note.wav", test_token())
        );
        assert!(raw[2].1.starts_with("GET ") && raw[2].2.is_empty());
        for (key, value) in [
            ("file_unique_id", json!("foreign")),
            ("file_id", json!("")),
            ("file_size", json!(MAX_AUDIO_BYTES + 1)),
            ("file_path", json!("../secret")),
            ("file_path", json!("https://foreign/voice.ogg")),
            ("file_path", json!("voice/%2e%2e/secret")),
        ] {
            let mut info = voice_file_info();
            info[key] = value;
            let server = Server::new(vec![identity(), file_reply(info)]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let error = format!("{:#}", bot.download_voice(&voice()).err().unwrap());
            assert!(
                !error.contains(&test_token())
                    && !error.contains("http")
                    && !error.contains("secret")
            );
            assert_eq!(server.requests().len(), 2);
        }
    }

    #[test]
    fn voice_download_enforces_reference_and_stream_bounds() {
        let server = Server::new(vec![identity()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let mut invalid = voice();
        invalid.duration = 0;
        assert!(bot.download_voice(&invalid).is_err());
        invalid.duration = 1;
        invalid.size = Some(MAX_VOICE_DOWNLOAD as u64 + 1);
        let oversized = bot.download_voice(&invalid).err().unwrap();
        assert!(crate::oversized_voice(&oversized), "{oversized:#}");
        assert!(format!("{oversized:#}").contains("over 20 MB"));
        assert_eq!(server.requests().len(), 1);
        for chunked in [false, true] {
            let server = Server::new(vec![
                identity(),
                file_reply(voice_file_info()),
                Reply {
                    chunked,
                    ..Reply::bytes(vec![0; MAX_VOICE_DOWNLOAD + 1])
                },
            ]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            assert!(bot.download_voice(&voice()).is_err());
            assert_eq!(server.requests().len(), 3);
        }
    }

    #[test]
    fn a_voice_note_telegram_finds_too_big_is_told_as_oversized() {
        let mut no_size = voice();
        no_size.size = None;
        let mut large = voice_file_info();
        large["file_size"] = json!(MAX_VOICE_DOWNLOAD + 1);
        for reply in [
            Reply::json(
                400,
                json!({"ok": false, "error_code": 400, "description": "Bad Request: file is too big"}),
            ),
            file_reply(large),
        ] {
            let server = Server::new(vec![identity(), reply]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let error = bot.download_voice(&no_size).err().unwrap();
            assert!(crate::oversized_voice(&error), "{error:#}");
            // Only getFile went out; the file itself was never asked for.
            assert_eq!(server.requests().len(), 2);
        }
        // No size up front, and a body past the limit, said or streamed.
        let mut sizeless = voice_file_info();
        sizeless.as_object_mut().unwrap().remove("file_size");
        for chunked in [false, true] {
            let server = Server::new(vec![
                identity(),
                file_reply(sizeless.clone()),
                Reply {
                    chunked,
                    ..Reply::bytes(vec![0; MAX_VOICE_DOWNLOAD + 1])
                },
            ]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let error = bot.download_voice(&no_size).err().unwrap();
            assert!(crate::oversized_voice(&error), "{error:#}");
        }
        // Another refusal is not mistaken for size.
        let server = Server::new(vec![
            identity(),
            Reply::json(
                400,
                json!({"ok": false, "error_code": 400, "description": "Bad Request: wrong file_id"}),
            ),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        assert!(!crate::oversized_voice(
            &bot.download_voice(&no_size).err().unwrap()
        ));
    }

    #[test]
    fn voice_download_never_retries_or_exposes_private_errors() {
        let server = Server::new(vec![
            identity(),
            Reply::json(
                429,
                json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 0}}),
            ),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        assert!(bot.download_voice(&voice()).is_err());
        assert_eq!(server.requests().len(), 2);
        let marker = "private-voice-response";
        for reply in [
            Reply {
                status: 302,
                headers: "Location: http://127.0.0.1:1/stolen\r\n".to_owned(),
                ..Reply::bytes(marker.as_bytes().to_vec())
            },
            Reply {
                status: 500,
                ..Reply::bytes(marker.as_bytes().to_vec())
            },
            Reply {
                disconnect: true,
                ..Reply::bytes(Vec::new())
            },
            Reply {
                delay: Duration::from_secs(30),
                ..Reply::bytes(wav())
            },
        ] {
            let server = Server::new(vec![identity(), file_reply(voice_file_info()), reply]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            bot.request_timeout = Duration::from_millis(500);
            let start = Instant::now();
            let error = format!("{:#}", bot.download_voice(&voice()).err().unwrap());
            assert!(
                !error.contains(marker)
                    && !error.contains(&test_token())
                    && !error.contains("http")
            );
            assert!(start.elapsed() < Duration::from_secs(10));
            assert_eq!(server.requests().len(), 3);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let server = Server::new(vec![
            identity(),
            Reply {
                stop: Some(stop.clone()),
                ..file_reply(voice_file_info())
            },
        ]);
        let mut bot = server.connect(stop);
        assert!(bot.download_voice(&voice()).is_err());
        assert_eq!(server.requests().len(), 2);
    }

    #[test]
    fn polling_decodes_one_largest_photo_or_image_document_with_optional_caption() {
        let mut captioned = photo_message();
        captioned["caption"] = json!("Explain the image");
        let mut document = message();
        document.as_object_mut().unwrap().remove("text");
        document["document"] = file_info("documents/image.webp");
        document["document"]["mime_type"] = json!("image/webp");
        document["document"]["thumbnail"] = photo_size("never-the-document", 64, 64);
        let mut variants = vec![photo_message(), captioned, document.clone()];
        document["document"]["mime_type"] = json!("application/pdf");
        variants.push(document);
        let mut nested = message();
        nested.as_object_mut().unwrap().remove("text");
        nested["reply_to_message"] = photo_message();
        variants.push(nested);
        let mut oversized = photo_message();
        oversized["photo"][1]["file_size"] = json!(MAX_IMAGE_BYTES + 1);
        variants.push(oversized);
        let mut ambiguous = photo_message();
        ambiguous["text"] = json!("not a text message");
        variants.push(ambiguous);
        let mut wrong_owner = photo_message();
        wrong_owner["from"]["id"] = json!(43);
        variants.push(wrong_owner);
        let mut bot_photo = photo_message();
        bot_photo["from"]["is_bot"] = json!(true);
        variants.push(bot_photo);
        let mut invalid_id = photo_message();
        invalid_id["photo"][1]["file_id"] = json!("x".repeat(MAX_FILE_ID + 1));
        variants.push(invalid_id);
        let mut unknown_media = photo_message();
        unknown_media["video"] = json!({"file_id": "other-media"});
        variants.push(unknown_media);
        let updates: Vec<_> = variants
            .into_iter()
            .enumerate()
            .map(|(index, message)| json!({"update_id": index, "message": message}))
            .collect();
        let server = Server::new(vec![
            identity(),
            Reply::json(200, json!({"ok": true, "result": updates})),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let updates = bot.poll(None, &[], &[]).unwrap();
        for update in &updates[..3] {
            assert!(update.authorized);
            assert_eq!(update.destination, destination());
            assert_eq!(update.photo.as_ref().unwrap().id, "original");
            assert!(update.callback.is_none());
        }
        assert!(updates[0].text.is_none());
        assert_eq!(updates[1].text.as_deref(), Some("Explain the image"));
        assert!(updates[2].text.is_none());
        assert!(updates[3].authorized);
        assert_eq!(updates[3].document.as_ref().unwrap().id, "original");
        assert!(updates[3].photo.is_none());
        assert!(updates[4..].iter().all(|update| !update.authorized
            && update.text.is_none()
            && update.photo.is_none()
            && update.callback.is_none()));
    }

    #[test]
    fn callbacks_require_owner_and_this_bots_accessible_private_message() {
        let mut queries = vec![callback_query(); 14];
        queries[1]["from"]["id"] = json!(43);
        queries[2]["from"]["is_bot"] = json!(true);
        queries[3]["message"]["from"]["id"] = json!(999);
        queries[4]["message"]["from"]["is_bot"] = json!(false);
        queries[5]["message"]["chat"]["id"] = json!(43);
        queries[6]["message"]["chat"]["type"] = json!("supergroup");
        queries[7]["inline_message_id"] = json!("inline");
        queries[8]["message"]["date"] = json!(0);
        queries[9]["message"]["edit_date"] = json!(2);
        queries[10]["message"]["forum_topic_created"] = json!({"name": "service"});
        queries[11]["message"]["message_thread_id"] = json!(-7);
        queries[12]["data"] = json!("x".repeat(65));
        queries[13]["id"] = json!("x".repeat(MAX_CALLBACK_ID + 1));
        let mut updates: Vec<_> = queries
            .into_iter()
            .enumerate()
            .map(|(index, query)| json!({"update_id": index, "callback_query": query}))
            .collect();
        let mut other_topic = callback_query();
        other_topic["message"]["message_thread_id"] = json!(9);
        updates.push(json!({"update_id": 14, "callback_query": other_topic}));
        updates.push(
            json!({"update_id": 15, "message": message(), "callback_query": callback_query()}),
        );
        let server = Server::new(vec![
            identity(),
            Reply::json(200, json!({"ok": true, "result": updates})),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let updates = bot.poll(None, &[], &[]).unwrap();
        assert!(updates[0].authorized);
        assert_eq!(updates[0].destination, destination());
        assert_eq!(updates[0].callback.as_ref().unwrap().data, "opaque");
        assert!(updates[0].text.is_none() && updates[0].photo.is_none());
        assert!(
            updates[1..14]
                .iter()
                .all(|update| !update.authorized && update.callback.is_none())
        );
        // The router checks token/topic equality; the adapter must not erase or
        // substitute the origin topic when decoding a valid owner's callback.
        assert!(updates[14].authorized);
        assert_eq!(updates[14].destination.thread.as_deref(), Some("9"));
        assert!(!updates[15].authorized);
    }

    #[test]
    fn question_replies_cannot_fall_through_across_topics_or_chats() {
        let mut prompt = message();
        prompt["from"] = json!({"id":123,"is_bot":true});
        prompt["text"] = json!(format!(
            "{}Enter a custom answer.",
            super::super::QUESTION_REPLY_PREFIX
        ));
        let mut original = message();
        original["reply_to_message"] = prompt;
        let mut variants = vec![original; 8];
        variants[1]["reply_to_message"]["message_thread_id"] = json!(9);
        variants[2]["reply_to_message"]["chat"]["id"] = json!(43);
        variants[3]["reply_to_message"]["message_id"] = json!(0);
        variants[4]["reply_to_message"]["text"] = json!("Ordinary assistant answer");
        variants[5]["reply_to_message"]["from"]["id"] = json!(999);
        variants[6]["reply_to_message"]["from"]["is_bot"] = json!(false);
        variants[7]["reply_to_message"]["text"] = json!("Pick an option");
        variants[7]["reply_to_message"]["reply_markup"] =
            json!({"inline_keyboard":[[{"text":"One","callback_data":"q:nonce"}]]});
        let updates: Vec<_> = variants
            .into_iter()
            .enumerate()
            .map(|(index, message)| json!({"update_id":index,"message":message}))
            .collect();
        let server = Server::new(vec![
            identity(),
            Reply::json(200, json!({"ok":true,"result":updates})),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let updates = bot.poll(None, &[], &[]).unwrap();
        for index in [0, 7] {
            assert!(updates[index].authorized);
            assert_eq!(updates[index].reply_to.as_deref(), Some("8"));
            assert!(updates[index].reply_text.is_none());
        }
        for update in &updates[1..4] {
            assert!(!update.authorized);
            assert!(update.text.is_none() && update.reply_to.is_none());
        }
        // Other text is quoted context, verified as this bot's or the owner's.
        assert!(updates[4].authorized && updates[4].reply_to.is_none());
        let quoted = updates[4].reply_text.as_ref().unwrap();
        assert_eq!(
            (quoted.text.as_str(), quoted.owner),
            ("Ordinary assistant answer", false)
        );
        for update in &updates[5..7] {
            assert!(!update.authorized);
            assert!(update.text.is_none() && update.reply_text.is_none());
        }
    }

    #[test]
    fn every_long_question_fragment_remains_a_question_reply() {
        let text = "Choose a route \u{1f680}\n".repeat(700);
        let parts = rendering::render(&text, Format::Question);
        let mut recovered = String::new();
        for (index, part) in parts.iter().enumerate() {
            let fragment = part.payload["text"].as_str().unwrap();
            assert!(fragment.encode_utf16().count() <= rendering::MAX_UNITS);
            let mut question = message();
            question["message_id"] = json!(100 + index);
            question["from"] = json!({"id":123,"is_bot":true});
            question["text"] = json!(fragment);
            let mut reply = message();
            reply["reply_to_message"] = question;
            let incoming =
                decode_update(&json!({"update_id":index,"message":reply}), 42, "123").unwrap();
            assert!(incoming.authorized);
            assert_eq!(incoming.reply_to, Some((100 + index).to_string()));
            recovered.push_str(
                fragment
                    .strip_prefix(super::super::QUESTION_PREFIX)
                    .unwrap(),
            );
        }
        assert_eq!(recovered, text);
    }

    #[test]
    fn downloads_pin_unique_identity_and_validate_actual_image_bytes() {
        let server = Server::new(vec![
            identity(),
            file_reply(file_info("photos/image.png")),
            Reply::bytes(png()),
            file_reply(file_info("photos/image.png")),
            Reply::bytes(b"not an image".to_vec()),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let image = bot.download(&photo()).unwrap();
        assert_eq!(image.bytes(), png());
        assert_eq!(image.mime(), "image/png");
        assert!(bot.download(&photo()).is_err());
        let raw: Vec<_> = server.raw_requests.try_iter().collect();
        assert_eq!(
            raw[2].0,
            format!("/file/bot{}/photos/image.png", test_token())
        );
        assert!(raw[2].1.starts_with("GET "));
        assert!(raw[2].2.is_empty());
        for key in ["file_unique_id", "file_size"] {
            let mut info = file_info("photos/image.png");
            info[key] = if key == "file_unique_id" {
                json!("foreign")
            } else {
                json!(MAX_IMAGE_BYTES + 1)
            };
            let server = Server::new(vec![identity(), file_reply(info)]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            assert!(bot.download(&photo()).is_err());
            assert_eq!(server.requests().len(), 2);
        }
    }

    #[test]
    fn download_paths_cannot_escape_telegram_file_origin() {
        for path in [
            "../secret",
            "photos/../secret",
            "/photos/image.png",
            "//foreign/image.png",
            "https://foreign/image.png",
            "photos/image.png?token=secret",
            "photos/image.png#fragment",
            "photos/%2e%2e/secret",
            "photos\\image.png",
            "photos//image.png",
            "./image.png",
        ] {
            let server = Server::new(vec![identity(), file_reply(file_info(path))]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let error = format!("{:#}", bot.download(&photo()).err().unwrap());
            assert!(!error.contains(path));
            assert!(!error.contains(&test_token()));
            assert_eq!(server.requests().len(), 2);
        }
    }

    #[test]
    fn image_download_enforces_declared_and_streamed_byte_limits() {
        let server = Server::new(vec![identity()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let mut oversized = photo();
        oversized.size = Some(MAX_IMAGE_BYTES as u64 + 1);
        assert!(bot.download(&oversized).is_err());
        assert_eq!(server.requests().len(), 1);

        for chunked in [false, true] {
            let server = Server::new(vec![
                identity(),
                file_reply(file_info("photos/image.png")),
                Reply {
                    chunked,
                    ..Reply::bytes(vec![0; MAX_IMAGE_BYTES + 1])
                },
            ]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            assert!(bot.download(&photo()).is_err());
            assert_eq!(server.requests().len(), 3);
        }
        let mut at_limit = png();
        at_limit.resize(MAX_IMAGE_BYTES, 0);
        let mut info = file_info("photos/image.png");
        info["file_size"] = json!(MAX_IMAGE_BYTES);
        let server = Server::new(vec![
            identity(),
            file_reply(info),
            Reply::bytes(at_limit.clone()),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let image = bot.download(&photo()).unwrap();
        assert_eq!(image.bytes(), at_limit);
    }

    #[test]
    fn download_redirects_errors_and_deadlines_never_leak_credentials() {
        let marker = "untrusted-file-response";
        for reply in [
            Reply {
                status: 302,
                headers: "Location: http://127.0.0.1:1/stolen\r\n".to_owned(),
                ..Reply::bytes(marker.as_bytes().to_vec())
            },
            Reply {
                status: 500,
                ..Reply::bytes(marker.as_bytes().to_vec())
            },
            Reply {
                disconnect: true,
                ..Reply::bytes(Vec::new())
            },
            Reply {
                delay: Duration::from_secs(30),
                ..Reply::bytes(png())
            },
        ] {
            let server = Server::new(vec![
                identity(),
                file_reply(file_info("photos/image.png")),
                reply,
            ]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            bot.request_timeout = Duration::from_millis(500);
            let start = Instant::now();
            let error = format!("{:#}", bot.download(&photo()).err().unwrap());
            assert!(
                !error.contains(marker)
                    && !error.contains(&test_token())
                    && !error.contains("http")
            );
            assert!(start.elapsed() < Duration::from_secs(10));
            assert_eq!(server.requests().len(), 3);
        }
    }
    #[test]
    fn webp_previews_upload_as_photos_with_preserved_pixels() {
        let pixels = [255, 0, 0, 255, 0, 0, 255, 128];
        let mut webp = Vec::new();
        image_webp::WebPEncoder::new(&mut webp)
            .encode(&pixels, 2, 1, image_webp::ColorType::Rgba8)
            .unwrap();
        let image = Image::from_bytes(webp).unwrap();
        let server = Server::new(vec![identity(), sent()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        bot.send_image(&destination(), &image, None).unwrap();
        let raw: Vec<_> = server.raw_requests.try_iter().collect();
        let (path, headers, body) = &raw[1];
        assert!(
            path.ends_with("/sendPhoto"),
            "WebP previews must use the photo viewer"
        );
        let boundary = headers
            .lines()
            .find_map(|header| {
                let (key, value) = header.split_once(':')?;
                key.eq_ignore_ascii_case("content-type").then(|| {
                    value
                        .trim()
                        .strip_prefix("multipart/form-data; boundary=")
                        .unwrap()
                })
            })
            .unwrap();
        let header = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"image.png\"\r\nContent-Type: image/png\r\n\r\n"
        );
        let start = body
            .windows(header.len())
            .position(|part| part == header.as_bytes())
            .unwrap()
            + header.len();
        let suffix = format!("\r\n--{boundary}--\r\n");
        assert!(body.ends_with(suffix.as_bytes()));
        let encoded = &body[start..body.len() - suffix.len()];
        let mut reader = png::Decoder::new(std::io::Cursor::new(encoded))
            .read_info()
            .unwrap();
        let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut decoded).unwrap();
        assert_eq!(
            (frame.width, frame.height, frame.color_type),
            (2, 1, png::ColorType::Rgba)
        );
        assert_eq!(&decoded[..frame.buffer_size()], pixels);
    }

    #[test]
    fn corrupt_webp_preview_fails_before_upload() {
        let mut bytes = Vec::new();
        image_webp::WebPEncoder::new(&mut bytes)
            .encode(&[255, 0, 0, 0, 0, 255], 2, 1, image_webp::ColorType::Rgb8)
            .unwrap();
        bytes.truncate(bytes.len() - 6);
        let image = Image::from_bytes(bytes).unwrap();
        let server = Server::new(vec![identity()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        assert!(bot.send_image(&destination(), &image, None).is_err());
        assert_eq!(server.requests().len(), 1);
    }

    #[test]
    fn image_uploads_use_binary_multipart_and_trusted_owner_topic_filename() {
        let mut wide = png();
        wide[16..20].copy_from_slice(&5001_u32.to_be_bytes());
        wide[20..24].copy_from_slice(&5000_u32.to_be_bytes());
        let mut wide_webp = Vec::new();
        image_webp::WebPEncoder::new(&mut wide_webp)
            .encode(&[0; 21 * 3], 21, 1, image_webp::ColorType::Rgb8)
            .unwrap();
        for (bytes, method, field, extension, mime) in [
            (png(), "sendPhoto", "photo", "png", "image/png"),
            (wide, "sendDocument", "document", "png", "image/png"),
            (wide_webp, "sendDocument", "document", "webp", "image/webp"),
        ] {
            let image = Image::from_bytes(bytes.clone()).unwrap();
            let server = Server::new(vec![identity(), sent()]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let caption = "muxscope-image\r\nA \"caption\"";
            bot.send_image(&destination(), &image, Some(caption))
                .unwrap();
            let raw: Vec<_> = server.raw_requests.try_iter().collect();
            let (path, headers, body) = &raw[1];
            assert!(path.ends_with(&format!("/{method}")));
            let boundary = headers
                .lines()
                .find_map(|header| {
                    let (key, value) = header.split_once(':')?;
                    key.eq_ignore_ascii_case("content-type").then(|| {
                        value
                            .trim()
                            .strip_prefix("multipart/form-data; boundary=")
                            .unwrap()
                            .to_owned()
                    })
                })
                .unwrap();
            assert!(!caption.contains(&boundary));
            for (name, value) in [
                ("chat_id", "42"),
                ("message_thread_id", "7"),
                ("caption", caption),
            ] {
                let part = format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                );
                assert!(
                    body.windows(part.len())
                        .any(|window| window == part.as_bytes())
                );
            }
            if method == "sendDocument" {
                let field = format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"disable_content_type_detection\"\r\n\r\ntrue\r\n"
                );
                assert!(
                    body.windows(field.len())
                        .any(|part| part == field.as_bytes())
                );
            }
            let header = format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"image.{extension}\"\r\nContent-Type: {mime}\r\n\r\n"
            );
            let start = body
                .windows(header.len())
                .position(|part| part == header.as_bytes())
                .unwrap()
                + header.len();
            let suffix = format!("\r\n--{boundary}--\r\n");
            assert_eq!(&body[start..body.len() - suffix.len()], bytes);
            assert!(body.ends_with(suffix.as_bytes()));
        }
    }

    #[test]
    fn image_mutations_retry_only_explicit_rate_limits_and_enforce_success_destination() {
        let image = Image::from_bytes(png()).unwrap();
        let limited = || {
            Reply::json(
                429,
                json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 0}}),
            )
        };
        let server = Server::new(vec![identity(), limited(), sent()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        bot.send_image(&destination(), &image, None).unwrap();
        let raw: Vec<_> = server.raw_requests.try_iter().collect();
        assert_eq!(raw.len(), 3);
        assert_eq!(raw[1].0, raw[2].0);
        assert_eq!(raw[1].2, raw[2].2);

        for reply in [
            Reply::json(500, json!({"ok": false, "description": test_token()})),
            Reply::json(429, json!({"ok": false, "error_code": 500})),
            Reply::json(
                200,
                json!({"ok": true, "result": {"message_id": 8, "chat": {"id": 43}, "message_thread_id": 7}}),
            ),
            Reply::json(
                200,
                json!({"ok": true, "result": {"message_id": 8, "chat": {"id": 42}, "message_thread_id": 9}}),
            ),
            Reply {
                disconnect: true,
                ..sent()
            },
            Reply::bytes(b"private image response".to_vec()),
            Reply {
                status: 307,
                headers: "Location: http://127.0.0.1:1/stolen\r\n".to_owned(),
                ..sent()
            },
        ] {
            let server = Server::new(vec![identity(), reply]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            let error = format!(
                "{:#}",
                bot.send_image(&destination(), &image, None).unwrap_err()
            );
            assert!(
                !error.contains(&test_token())
                    && !error.contains("http")
                    && !error.contains("private image response")
            );
            assert_eq!(server.requests().len(), 2);
        }
        let server = Server::new(vec![identity(), limited(), limited()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        assert!(bot.send_image(&destination(), &image, None).is_err());
        assert_eq!(server.requests().len(), 3);
    }

    #[test]
    fn image_and_callback_outbound_validation_prevents_http_requests() {
        let server = Server::new(vec![identity()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let image = Image::from_bytes(png()).unwrap();
        let foreign = Destination {
            channel: "43".to_owned(),
            thread: Some("7".to_owned()),
            group: None,
        };
        assert!(bot.send_image(&foreign, &image, None).is_err());
        assert!(
            bot.send_image(&destination(), &image, Some(&"x".repeat(1025)))
                .is_err()
        );
        assert!(bot.answer_callback("", "ok").is_err());
        assert!(
            bot.answer_callback(&"x".repeat(MAX_CALLBACK_ID + 1), "ok")
                .is_err()
        );
        assert!(bot.answer_callback("query", &"x".repeat(201)).is_err());
        assert_eq!(server.requests().len(), 1);

        let server = Server::new(vec![
            identity(),
            Reply::json(200, json!({"ok": true, "result": true})),
            Reply::json(200, json!({"ok": true, "result": false})),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        bot.answer_callback("query", "Choice accepted").unwrap();
        assert!(bot.answer_callback("query", "").is_err());
        let requests = server.requests();
        assert_eq!(requests[1].0, "answerCallbackQuery");
        assert_eq!(
            requests[1].1,
            json!({"callback_query_id": "query", "text": "Choice accepted"})
        );
    }

    #[test]
    fn sends_allow_only_bounded_callback_buttons_not_arbitrary_reply_markup() {
        let keyboard = json!({"inline_keyboard": [[{"text": "One", "callback_data": "one"}, {"text": "Two", "callback_data": "two"}]]});
        let server = Server::new(vec![identity(), sent()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let mut rendered = bot.render("Choose", Format::Plain).unwrap().remove(0);
        rendered.payload["reply_markup"] = keyboard.clone();
        rendered.payload["chat_id"] = json!(99);
        rendered.payload["message_thread_id"] = json!(99);
        bot.send(&destination(), &rendered).unwrap();
        for markup in [
            json!({"keyboard": [["One"]]}),
            json!({"inline_keyboard": [[{"text": "Link", "url": "https://example.invalid"}]]}),
            json!({"inline_keyboard": [[{"text": "Mixed", "callback_data": "one", "url": "https://example.invalid"}]]}),
            json!({"inline_keyboard": [[{"text": "App", "web_app": {"url": "https://example.invalid"}}]]}),
            json!({"inline_keyboard": [[{"text": "Long", "callback_data": "x".repeat(65)}]]}),
            json!({"inline_keyboard": [[{"text": "x".repeat(129), "callback_data": "one"}]]}),
            json!({"inline_keyboard": [], "force_reply": true}),
        ] {
            rendered.payload["reply_markup"] = markup;
            assert!(bot.send(&destination(), &rendered).is_err());
        }
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].1["reply_markup"], keyboard);
        assert_eq!(requests[1].1["chat_id"], 42);
        assert_eq!(requests[1].1["message_thread_id"], 7);
    }
}
