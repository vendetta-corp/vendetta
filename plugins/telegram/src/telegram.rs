use super::{
    Callback, Capabilities, Destination, Format, Incoming, InputOutcome, MAX_DOCUMENT_BYTES,
    RemoteDocument, RemotePhoto, RemoteVoice, RenameOutcome, Rendered, ReplyDocument, ReplyPhoto,
    ReplyText, TelegramSettings, Transport, inbox::Inbox,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use vendetta_media::{Image, MAX_IMAGE_BYTES};
use vendetta_transcription::{Audio, MAX_AUDIO_BYTES};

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
    collections::{HashMap, HashSet, hash_map::RandomState},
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
/// The largest linked document a reply sends: one upload stays within
/// [`FILE_TIMEOUT`] on a slow link, well below Telegram's 50 MB.
const MAX_REPLY_FILE_BYTES: u64 = 20 * 1024 * 1024;
const FILE_TIMEOUT: Duration = Duration::from_secs(45);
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
    /// What is sent now is an approval: it sounds even in a muted chat.
    alerting: bool,
    /// The newest message seen in each topic, sent or received: IDs grow
    /// across the owner's chat.
    newest: std::sync::Mutex<HashMap<Option<String>, i64>>,
    /// A final reply's linked documents, checked and sent as documents.
    files: crate::linked_files::LinkedFiles,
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
        // The explicit 429 branch below is the sole retry.
        let config = vendetta_http::strict(HTTP_TIMEOUT).https_only(true).build();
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
            alerting: false,
            newest: Default::default(),
            files: crate::linked_files::LinkedFiles::new(MAX_REPLY_FILE_BYTES),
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
        client.use_endpoint(Some(format!("http://{address}")));
        client.verify_identity()?;
        Ok(client)
    }

    /// Points the client at a loopback test endpoint, reached over plain
    /// HTTP and never through a proxy.
    #[cfg(test)]
    fn use_endpoint(&mut self, endpoint: Option<String>) {
        if endpoint.is_some() {
            let config = vendetta_http::strict(HTTP_TIMEOUT)
                .https_only(false)
                .proxy(None)
                .build();
            self.agent = ureq::Agent::new_with_config(config);
        }
        self.endpoint = endpoint;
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
                let refused = if method == "editMessageText"
                    && status == 400
                    && [
                        "Bad Request: message to edit not found",
                        "Bad Request: message can't be edited",
                        "Bad Request: MESSAGE_TOO_LONG",
                        "Bad Request: message is too long",
                    ]
                    .contains(&description.as_str())
                {
                    anyhow::Error::new(super::MessageGone)
                } else {
                    anyhow::Error::new(super::Refused { retry_after: None })
                };
                return Err(refused.context(format!(
                    "Telegram {method} refused ({status}): {description}"
                )));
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
            if method.starts_with("send") {
                for message in result
                    .as_array()
                    .map_or(std::slice::from_ref(&result), Vec::as_slice)
                {
                    if let Some(id) = message["message_id"].as_i64() {
                        let thread = message["message_thread_id"]
                            .as_i64()
                            .map(|id| id.to_string());
                        self.note_newest(thread, id);
                    }
                }
            }
            return Ok(result);
        }
    }

    /// Notes a message in a topic, so a newer one there is known to follow.
    fn note_newest(&self, thread: Option<String>, id: i64) {
        let mut newest = self
            .newest
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let held = newest.entry(thread).or_insert(id);
        *held = (*held).max(id);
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
            || !self.alerting
                && destination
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
        for update in &incoming {
            if let Some(id) = update.message_id.as_deref().and_then(|id| id.parse().ok()) {
                self.note_newest(update.destination.thread.clone(), id);
            }
        }
        Ok(incoming)
    }

    /// An independent client for one background request with the same identity.
    fn clone_client(&self) -> Result<Self> {
        let mut poller = Self::new(self.token.clone(), self.owner_id, self.stop.clone())?;
        poller.username = self.username.clone();
        #[cfg(test)]
        {
            poller.use_endpoint(self.endpoint.clone());
            poller.request_timeout = self.request_timeout;
        }
        Ok(poller)
    }
}

impl Transport for Telegram {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            groups_projects: false,
            owner_chat: true,
            settles_unbound_deletions: true,
            retries_voice: true,
            takes_files: true,
            ..Capabilities::default()
        }
    }
    fn topic_word(&self) -> &'static str {
        "Telegram topic"
    }
    fn bot_username(&self) -> Option<&str> {
        self.username.as_deref()
    }

    fn set_quiet(&mut self, quiet: bool) {
        self.quiet = quiet;
    }

    fn set_alerting(&mut self, alerting: bool) {
        self.alerting = alerting;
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

    /// The private chat outside its topics.
    fn root_chat(&self) -> Option<Destination> {
        Some(Destination {
            channel: self.owner.clone(),
            thread: None,
            group: None,
        })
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

    fn create_group(&mut self, _project: &str, _name: &str) -> Result<String> {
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

    fn is_newest(&self, destination: &Destination, id: &str) -> Option<bool> {
        let id: i64 = id.parse().ok()?;
        let newest = self
            .newest
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        Some(
            newest
                .get(&destination.thread)
                .is_none_or(|newest| *newest <= id),
        )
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
                "This voice note is over 20 MB, more than Telegram lets Vendetta download; send it in shorter parts".into(),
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
                    "This voice note is over 20 MB, more than Telegram lets Vendetta download; send it in shorter parts".into(),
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
        let boundary = format!("vendetta-image-{:016x}", RandomState::new().hash_one(0_u8));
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

    fn pin_media(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &std::path::Path,
    ) -> std::result::Result<crate::app_wire::BlobRef, vendetta_media::video::Refusal> {
        self.files.pin(anchor, kind, path)
    }

    fn send_media(
        &mut self,
        destination: &Destination,
        anchor: &str,
        media: &crate::Attached,
    ) -> Result<()> {
        let file = self.files.read(anchor, &media.blob)?;
        let payload = self.destination(destination, false)?;
        // The link's text, when it says more than the file's name.
        let caption = Some(media.label.as_str()).filter(|label| {
            !label.is_empty()
                && *label != file.name
                && label.encode_utf16().count() <= 1024
                && !label.chars().any(char::is_control)
        });
        let boundary = format!("vendetta-file-{:016x}", RandomState::new().hash_one(0_u8));
        ensure!(
            !file
                .bytes
                .windows(boundary.len())
                .any(|part| part == boundary.as_bytes())
                && !caption.is_some_and(|caption| caption.contains(&boundary))
                && !file.name.contains(&boundary),
            "Telegram document multipart delimiter collision"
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
        if let Some(caption) = caption {
            prefix.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"caption\"\r\n\r\n{caption}\r\n"
            ));
        }
        prefix.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"document\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
            file.name, file.mime
        ));
        let suffix = format!("\r\n--{boundary}--\r\n");
        let content_type = format!("multipart/form-data; boundary={boundary}");
        let result = self.request_body(
            "sendDocument",
            RequestBody::Multipart {
                prefix: &prefix,
                image: &file.bytes,
                suffix: &suffix,
                content_type: &content_type,
            },
            Instant::now() + FILE_TIMEOUT,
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
        ..Incoming::new(Destination {
            channel,
            thread,
            group: None,
        })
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
        kept: false,
        video: false,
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
    ensure!(
        vendetta_chat_router::sleep_until(deadline, stop),
        "Telegram messaging is stopping"
    );
    Ok(())
}

#[cfg(test)]
mod tests;
