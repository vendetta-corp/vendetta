//! Reusable Telegram Bot API client, typed errors, and validation helpers.

use anyhow::{Context, Result, anyhow, ensure};
use serde_json::{Value, json};
use std::{
    collections::hash_map::RandomState,
    hash::BuildHasher,
    io::Read,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::{Duration, Instant},
};
use vendetta_media::{
    Image, MAX_DOCUMENT_BYTES, MAX_IMAGE_BYTES, RemoteDocument, RemotePhoto, RemoteVoice,
};

pub const HTTP_TIMEOUT: Duration = Duration::from_secs(8);
/// The largest linked document a reply sends: one upload stays within
/// [`FILE_TIMEOUT`] on a slow link, well below Telegram's 50 MB.
pub const MAX_REPLY_FILE_BYTES: u64 = 20 * 1024 * 1024;
pub const FILE_TIMEOUT: Duration = Duration::from_secs(45);
pub const MAX_RESPONSE: u64 = 2 * 1024 * 1024;
pub const STOP_INTERVAL: Duration = Duration::from_millis(25);
pub const MAX_RETRY_AFTER: u64 = 3;
pub const MAX_FILE_ID: usize = 512;
pub const MAX_CALLBACK_ID: usize = 256;
/// The most the Bot API's getFile serves; a larger voice note is told, never fetched.
pub const MAX_VOICE_DOWNLOAD: usize = 20 * 1024 * 1024;
/// Telegram's own upload ceiling: a voice note's reported size within it is kept.
pub const MAX_VOICE_REFERENCE: usize = 2 * 1024 * 1024 * 1024;

/// Requests that send nothing: a stop leaves them unanswered. Not `getUpdates`, whose callers
/// poll on a thread nobody waits for.
const SENDS_NOTHING: [&str; 3] = ["getMe", "getFile", "sendChatAction"];

/// Telegram explicitly refused the request (e.g., 4xx or unretried 429), or a stop came before it
/// was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub retry_after: Option<Duration>,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the platform refused the request; nothing was delivered")
    }
}

/// Media payload and metadata for Telegram multipart upload endpoints.
pub struct UploadMedia<'a> {
    pub chat_id: i64,
    pub thread_id: Option<i64>,
    pub reply_to_message_id: Option<i64>,
    pub disable_notification: bool,
    pub disable_content_type_detection: bool,
    pub caption: Option<&'a str>,
    pub filename: &'a str,
    pub mime: &'a str,
    pub bytes: &'a [u8],
}

struct MultipartTarget<'a> {
    method: &'static str,
    field: &'a str,
    boundary_prefix: &'a str,
}

impl std::error::Error for Refused {}

/// Telegram reported that an edited message had identical content or markup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageNotModified;

impl std::fmt::Display for MessageNotModified {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Telegram message is not modified")
    }
}

impl std::error::Error for MessageNotModified {}

/// Telegram refused an edit because the target message is gone or cannot be edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageGone;

impl std::fmt::Display for MessageGone {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("the message to edit is gone or cannot be edited")
    }
}

impl std::error::Error for MessageGone {}

/// Telegram will not serve a file this large to a bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileTooBig;

impl std::fmt::Display for FileTooBig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Telegram file is too big to download")
    }
}

impl std::error::Error for FileTooBig {}

/// Request payload passed to [`BotClient::request_body`].
pub enum RequestBody<'a> {
    Json(&'a Value),
    Multipart {
        prefix: &'a str,
        bytes: &'a [u8],
        suffix: &'a str,
        content_type: &'a str,
    },
    MultipartRaw {
        body: &'a [u8],
        content_type: &'a str,
    },
}

/// One photo item in a `sendMediaGroup` upload.
pub struct MediaGroupPhoto<'a> {
    pub filename: &'a str,
    pub mime: &'a str,
    pub bytes: &'a [u8],
}

/// Verified bot identity returned by [`BotClient::get_me`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotIdentity {
    pub id: i64,
    pub account: String,
    pub username: Option<String>,
    pub has_topics_enabled: bool,
}

/// How often a request under way looks for a stop.
const WATCH_INTERVAL: Duration = Duration::from_millis(100);

/// A client's wind-down, once its plugin is asked to stop.
struct WindDown {
    asked: Arc<dyn Fn() -> bool + Send + Sync>,
    grace: Duration,
    /// What the grace counts from: the stop as first noticed, or the start of a send it found
    /// under way that then failed.
    since: Mutex<Option<Instant>>,
}

impl WindDown {
    /// Whether to stop, noting when that was first seen.
    fn noticed(&self) -> bool {
        let asked = (self.asked)();
        if asked {
            self.since().get_or_insert_with(Instant::now);
        }
        asked
    }

    /// Runs a request, noticing a stop that comes meanwhile.
    fn watch<T>(&self, request: impl FnOnce() -> T) -> T {
        let (done, ended) = mpsc::channel::<()>();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                while !self.noticed()
                    && ended.recv_timeout(WATCH_INTERVAL) == Err(RecvTimeoutError::Timeout)
                {
                }
            });
            // Dropped at its end, which ends the watch.
            let _done = done;
            request()
        })
    }

    /// A send begun at `began` failed.
    fn failed(&self, began: Instant) {
        if self.noticed() {
            let mut since = self.since();
            *since = since.map(|since| since.min(began));
        }
    }

    fn over(&self) -> bool {
        self.since()
            .is_some_and(|since| since.elapsed() >= self.grace)
    }

    fn since(&self) -> MutexGuard<'_, Option<Instant>> {
        self.since.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

// Deliberately not Debug: the API URL necessarily embeds the credential.
pub struct BotClient {
    agent: ureq::Agent,
    token: String,
    account: String,
    stop: Arc<AtomicBool>,
    wind_down: Option<WindDown>,
    #[cfg(any(test, feature = "testing"))]
    endpoint: Option<String>,
    #[cfg(any(test, feature = "testing"))]
    pub request_timeout: Duration,
}

impl BotClient {
    /// Creates a new Telegram Bot API client validated against the token's bot ID.
    pub fn new(token: String, stop: Arc<AtomicBool>) -> Result<Self> {
        let account = token_account(&token)?;
        // The explicit 429 branch below is the sole retry.
        Ok(Self {
            agent: vendetta_http::agent(vendetta_http::strict_for(HTTP_TIMEOUT, true)),
            token,
            account,
            stop,
            wind_down: None,
            #[cfg(any(test, feature = "testing"))]
            endpoint: None,
            #[cfg(any(test, feature = "testing"))]
            request_timeout: HTTP_TIMEOUT,
        })
    }

    /// Creates a client pointed at a loopback HTTP test endpoint with no proxy.
    #[cfg(any(test, feature = "testing"))]
    pub fn for_test(token: &str, api_base: &str, stop: Arc<AtomicBool>) -> Result<Self> {
        let address = api_base
            .strip_prefix("http://")
            .and_then(|address| address.parse::<std::net::SocketAddr>().ok())
            .filter(|address| address.ip().is_loopback())
            .ok_or_else(|| anyhow!("Telegram test endpoint must be a loopback address"))?;
        let mut client = Self::new(token.to_owned(), stop)?;
        client.use_endpoint(Some(format!("http://{address}")));
        Ok(client)
    }

    /// Points the client at a loopback test endpoint, reached over plain
    /// HTTP and never through a proxy.
    #[cfg(any(test, feature = "testing"))]
    pub fn use_endpoint(&mut self, endpoint: Option<String>) {
        if endpoint.is_some() {
            self.agent = vendetta_http::agent(vendetta_http::strict_for(HTTP_TIMEOUT, false));
        }
        self.endpoint = endpoint;
    }

    /// Overrides the per-request timeout used by [`BotClient::deadline`] and [`BotClient::download_deadline`].
    #[cfg(any(test, feature = "testing"))]
    pub fn set_request_timeout(&mut self, timeout: Duration) {
        self.request_timeout = timeout;
    }

    /// Numeric bot user ID parsed from the bot token.
    pub fn account(&self) -> &str {
        &self.account
    }

    /// Shared shutdown signal checked before and during requests.
    pub fn stop(&self) -> &Arc<AtomicBool> {
        &self.stop
    }

    /// Winds down once `asked` to stop, before [`Self::stop`] ends it: what sends nothing is left
    /// at once, and what sends begins only within `grace`, so a hanging Telegram holds up the stop
    /// for one request and not for each one queued.
    pub fn winding_down(
        mut self,
        asked: Arc<dyn Fn() -> bool + Send + Sync>,
        grace: Duration,
    ) -> Self {
        self.wind_down = Some(WindDown {
            asked,
            grace,
            since: Mutex::default(),
        });
        self
    }

    /// Whether the plugin stops, so what sends nothing is no longer waited for.
    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.wind_down.as_ref().is_some_and(WindDown::noticed)
    }

    /// Refuses a request, not made yet, that a stop leaves no time for.
    fn may_begin(&self, sends_nothing: bool) -> Result<()> {
        check_stop(&self.stop)?;
        if let Some(down) = &self.wind_down
            && down.noticed()
            && (sends_nothing || down.over())
        {
            return Err(stopped());
        }
        Ok(())
    }

    /// An independent client for one background request with the same identity.
    pub fn clone_client(&self) -> Result<Self> {
        let clone = self.clone_with_stop(self.stop.clone())?;
        Ok(match &self.wind_down {
            Some(down) => clone.winding_down(down.asked.clone(), down.grace),
            None => clone,
        })
    }

    /// [`Self::clone_client`], ended by `stop` alone instead of this client's own signals.
    pub fn clone_with_stop(&self, stop: Arc<AtomicBool>) -> Result<Self> {
        let poller = Self::new(self.token.clone(), stop)?;
        #[cfg(any(test, feature = "testing"))]
        let mut poller = poller;
        #[cfg(any(test, feature = "testing"))]
        {
            poller.use_endpoint(self.endpoint.clone());
            poller.request_timeout = self.request_timeout;
        }
        Ok(poller)
    }

    /// Base Bot API URL (`https://api.telegram.org` in production).
    pub fn endpoint(&self) -> &str {
        #[cfg(any(test, feature = "testing"))]
        if let Some(endpoint) = &self.endpoint {
            return endpoint;
        }
        "https://api.telegram.org"
    }

    /// Deadline for standard Bot API JSON/photo requests.
    pub fn deadline(&self) -> Instant {
        #[cfg(any(test, feature = "testing"))]
        let timeout = self.request_timeout;
        #[cfg(not(any(test, feature = "testing")))]
        let timeout = HTTP_TIMEOUT;
        Instant::now() + timeout
    }

    /// Deadline covering both `getFile` and the file transfer.
    pub fn download_deadline(&self) -> Instant {
        #[cfg(any(test, feature = "testing"))]
        let timeout = self.request_timeout;
        // Covers `getFile` and the transfer: a phone upload can still be settling.
        #[cfg(not(any(test, feature = "testing")))]
        let timeout = Duration::from_secs(60);
        Instant::now() + timeout
    }

    /// Verifies the token against `getMe` without requiring private-chat topics.
    pub fn get_me(&self) -> Result<BotIdentity> {
        let identity = self.request("getMe", &json!({}))?;
        let id = identity["id"].as_i64();
        ensure!(
            identity["is_bot"] == true
                && id.map(|id| id.to_string()).as_ref() == Some(&self.account),
            "Telegram credential does not match bot identity"
        );
        Ok(BotIdentity {
            id: id.expect("verified above"),
            account: self.account.clone(),
            username: identity["username"]
                .as_str()
                .filter(|name| valid_username(name))
                .map(str::to_owned),
            has_topics_enabled: identity["has_topics_enabled"] == true,
        })
    }

    /// Sends a JSON Bot API request with default deadline and bounded 429 retry.
    pub fn request(&self, method: &'static str, payload: &Value) -> Result<Value> {
        self.request_body(method, RequestBody::Json(payload), self.deadline())
    }

    /// Sends a Bot API request with an explicit deadline and bounded 429 retry.
    pub fn request_body(
        &self,
        method: &'static str,
        body: RequestBody<'_>,
        deadline: Instant,
    ) -> Result<Value> {
        self.request_body_with_retry(method, body, deadline, true)
    }

    /// Sends a Bot API request, optionally retrying once on a short 429 `retry_after`.
    pub fn request_body_with_retry(
        &self,
        method: &'static str,
        body: RequestBody<'_>,
        deadline: Instant,
        allow_retry: bool,
    ) -> Result<Value> {
        let mut retried = false;
        let sends_nothing = SENDS_NOTHING.contains(&method);
        let url = format!("{}/bot{}/{method}", self.endpoint(), self.token);
        loop {
            self.may_begin(sends_nothing)?;
            let began = Instant::now();
            let remaining = deadline.saturating_duration_since(began);
            ensure!(!remaining.is_zero(), "Telegram operation deadline exceeded");
            let request = self
                .agent
                .post(&url)
                .config()
                .timeout_global(Some(remaining))
                .build();
            let send = || match &body {
                RequestBody::Json(payload) if sends_nothing => {
                    let payload = (*payload).clone();
                    vendetta_http::cut(
                        || self.stopping(),
                        move || read_answer(method, request.send_json(&payload)),
                    )
                    .unwrap_or_else(|| Err(stopped()))
                }
                RequestBody::Json(payload) => read_answer(method, request.send_json(payload)),
                RequestBody::Multipart {
                    prefix,
                    bytes,
                    suffix,
                    content_type,
                } => {
                    // Rebuild the borrowed reader only after an explicit 429.
                    // The payload bytes themselves are never cloned or encoded as text.
                    let mut reader = prefix.as_bytes().chain(*bytes).chain(suffix.as_bytes());
                    let response = request
                        .header("Content-Type", *content_type)
                        .header(
                            "Content-Length",
                            (prefix.len() + bytes.len() + suffix.len()).to_string(),
                        )
                        .send(ureq::SendBody::from_reader(&mut reader));
                    read_answer(method, response)
                }
                RequestBody::MultipartRaw { body, content_type } => {
                    let mut slice = *body;
                    let response = request
                        .header("Content-Type", *content_type)
                        .header("Content-Length", body.len().to_string())
                        .send(ureq::SendBody::from_reader(&mut slice));
                    read_answer(method, response)
                }
            };
            let answer = match &self.wind_down {
                Some(down) if !sends_nothing => {
                    let answer = down.watch(send);
                    if answer.is_err() {
                        down.failed(began);
                    }
                    answer
                }
                _ => send(),
            };
            let (status, mut envelope) = answer?;
            if (status == 429 || status == 200)
                && envelope["ok"] == false
                && envelope["error_code"] == 429
            {
                let requested = envelope["parameters"]["retry_after"].as_u64();
                // A rate limit is an explicit refusal: nothing was sent.
                let refused = || {
                    let retry_after = Duration::from_secs(requested.unwrap_or(1).clamp(1, 300));
                    anyhow::Error::new(Refused {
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
                let again = Instant::now() + delay;
                if again >= deadline || !self.waits_until(again) {
                    return Err(refused());
                }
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
                    anyhow::Error::new(MessageGone)
                } else {
                    anyhow::Error::new(Refused { retry_after: None })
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
            return envelope
                .get_mut("result")
                .map(Value::take)
                .filter(|result| !result.is_null())
                .ok_or_else(|| {
                    anyhow!("Telegram {method} invalid success response; outcome may be uncertain")
                });
        }
    }

    /// Sleeps until `deadline`; false once the plugin stops.
    fn waits_until(&self, deadline: Instant) -> bool {
        while !self.stopping() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return true;
            }
            std::thread::sleep(remaining.min(STOP_INTERVAL));
        }
        false
    }

    /// Resolves `getFile` and downloads the file bytes within `limit`.
    pub fn download_file(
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
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "Telegram operation deadline exceeded");
        let url = format!("{}/file/bot{}/{path}", self.endpoint(), self.token);
        let request = self
            .agent
            .get(&url)
            .config()
            .timeout_global(Some(remaining))
            .build();
        vendetta_http::cut(|| self.stopping(), move || fetch(request, limit)).ok_or_else(stopped)?
    }

    /// Calls `getUpdates`, rejecting negative offsets that discard Telegram's queue.
    pub fn get_updates(
        &self,
        offset: Option<i64>,
        timeout_secs: u64,
        limit: u8,
        allowed_updates: &[&str],
    ) -> Result<Value> {
        self.get_updates_with_deadline(
            offset,
            timeout_secs,
            limit,
            allowed_updates,
            self.deadline(),
        )
    }

    /// Calls `getUpdates` with an explicit deadline, rejecting negative offsets.
    pub fn get_updates_with_deadline(
        &self,
        offset: Option<i64>,
        timeout_secs: u64,
        limit: u8,
        allowed_updates: &[&str],
        deadline: Instant,
    ) -> Result<Value> {
        let mut payload =
            json!({"timeout": timeout_secs, "limit": limit, "allowed_updates": allowed_updates});
        if let Some(offset) = offset {
            // Negative offsets explicitly discard Telegram's pending queue.
            ensure!(
                offset >= 0,
                "Telegram polling offset must not discard pending updates"
            );
            payload["offset"] = json!(offset);
        }
        self.request_body("getUpdates", RequestBody::Json(&payload), deadline)
    }

    /// Calls `getUpdates` with a long-poll deadline covering `timeout_secs` and
    /// validates the returned update array (`<= 100` updates).
    pub fn get_updates_long_poll(
        &self,
        offset: Option<i64>,
        timeout_secs: u64,
        limit: u8,
        allowed_updates: &[&str],
    ) -> Result<Vec<Value>> {
        let deadline = if timeout_secs == 0 {
            self.deadline()
        } else {
            Instant::now() + Duration::from_secs(timeout_secs.saturating_add(10))
        };
        let result =
            self.get_updates_with_deadline(offset, timeout_secs, limit, allowed_updates, deadline)?;
        Ok(parse_updates_batch(&result)?.to_vec())
    }

    /// Sends one rendered [`crate::render::Chunk`] via `sendMessage`, optionally
    /// falling back once to plain text if Telegram refuses entity formatting.
    pub fn send_chunk(
        &self,
        chat_id: i64,
        thread_id: Option<i64>,
        reply_to_message_id: Option<i64>,
        disable_notification: bool,
        chunk: &crate::render::Chunk,
        fallback_plain: bool,
    ) -> Result<Value> {
        let mut payload = json!({
            "chat_id": chat_id,
            "text": chunk.text,
            "link_preview_options": {"is_disabled": true},
        });
        if !chunk.entities.is_empty() {
            payload["entities"] = json!(chunk.entities);
        }
        if let Some(tid) = thread_id {
            payload["message_thread_id"] = json!(tid);
        }
        if let Some(rid) = reply_to_message_id {
            payload["reply_to_message_id"] = json!(rid);
            // Its sender may have deleted that message since.
            payload["allow_sending_without_reply"] = json!(true);
        }
        if disable_notification {
            payload["disable_notification"] = json!(true);
        }
        match self.request("sendMessage", &payload) {
            Ok(result) => Ok(result),
            Err(error)
                if fallback_plain
                    && error
                        .downcast_ref::<Refused>()
                        .is_some_and(|refused| refused.retry_after.is_none())
                    && payload.get("entities").is_some() =>
            {
                let mut plain_payload = payload;
                if let Some(map) = plain_payload.as_object_mut() {
                    map.remove("entities");
                }
                self.request("sendMessage", &plain_payload)
            }
            Err(error) => Err(error),
        }
    }

    /// Uploads 2..=10 [`Image`]s as a single album via `sendMediaGroup`.
    pub fn send_media_group_images(
        &self,
        chat_id: i64,
        thread_id: Option<i64>,
        reply_to_message_id: Option<i64>,
        disable_notification: bool,
        images: &[Image],
        deadline: Instant,
    ) -> Result<Value> {
        let filenames: Vec<String> = images
            .iter()
            .enumerate()
            .map(|(i, img)| format!("image-{i}.{}", img.extension()))
            .collect();
        let items: Vec<MediaGroupPhoto<'_>> = images
            .iter()
            .zip(&filenames)
            .map(|(img, name)| MediaGroupPhoto {
                filename: name,
                mime: img.mime(),
                bytes: img.bytes(),
            })
            .collect();
        self.send_media_group_photos(
            chat_id,
            thread_id,
            reply_to_message_id,
            disable_notification,
            &items,
            deadline,
        )
    }

    /// Calls `sendChatAction` (e.g., `"typing"`) for a chat or forum topic.
    pub fn send_chat_action(
        &self,
        chat_id: i64,
        thread_id: Option<i64>,
        action: &str,
    ) -> Result<Value> {
        let mut payload = json!({"chat_id": chat_id, "action": action});
        if let Some(thread_id) = thread_id {
            payload["message_thread_id"] = json!(thread_id);
        }
        self.request("sendChatAction", &payload)
    }

    /// Calls `setMessageReaction` once without retrying.
    pub fn set_message_reaction(
        &self,
        chat_id: i64,
        message_id: i64,
        emoji: &str,
        is_big: bool,
    ) -> Result<()> {
        let payload = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "reaction": [{"type": "emoji", "emoji": emoji}],
            "is_big": is_big,
        });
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

    /// Uploads raw photo bytes via `sendPhoto` multipart form data.
    pub fn send_photo_bytes(&self, media: UploadMedia<'_>) -> Result<Value> {
        self.send_multipart(
            MultipartTarget {
                method: "sendPhoto",
                field: "photo",
                boundary_prefix: "vendetta-image",
            },
            media,
            self.deadline(),
        )
    }

    /// Uploads 2..=10 photos as a single album via `sendMediaGroup` multipart form data.
    pub fn send_media_group_photos(
        &self,
        chat_id: i64,
        thread_id: Option<i64>,
        reply_to_message_id: Option<i64>,
        disable_notification: bool,
        items: &[MediaGroupPhoto<'_>],
        deadline: Instant,
    ) -> Result<Value> {
        ensure!(
            (2..=10).contains(&items.len()),
            "Telegram sendMediaGroup requires 2 to 10 photos"
        );
        let boundary = format!("vendetta-album-{:016x}", RandomState::new().hash_one(0_u8));
        let media: Vec<Value> = items
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                ensure!(
                    !item
                        .bytes
                        .windows(boundary.len())
                        .any(|part| part == boundary.as_bytes())
                        && !item.filename.contains(&boundary),
                    "Telegram multipart delimiter collision"
                );
                Ok(json!({
                    "type": "photo",
                    "media": format!("attach://file{idx}"),
                }))
            })
            .collect::<Result<_>>()?;
        let media_json = serde_json::to_string(&media)?;
        let total_bytes: usize = items.iter().map(|i| i.bytes.len()).sum();
        let mut body = Vec::with_capacity(total_bytes + 1024);
        let mut push_field = |name: &str, value: &str| {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                )
                .as_bytes(),
            );
        };
        push_field("chat_id", &chat_id.to_string());
        if let Some(thread) = thread_id {
            push_field("message_thread_id", &thread.to_string());
        }
        if let Some(reply_id) = reply_to_message_id {
            push_field("reply_to_message_id", &reply_id.to_string());
            push_field("allow_sending_without_reply", "true");
        }
        if disable_notification {
            push_field("disable_notification", "true");
        }
        push_field("media", &media_json);
        for (idx, item) in items.iter().enumerate() {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"file{idx}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
                    item.filename, item.mime
                )
                .as_bytes(),
            );
            body.extend_from_slice(item.bytes);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        let content_type = format!("multipart/form-data; boundary={boundary}");
        self.request_body(
            "sendMediaGroup",
            RequestBody::MultipartRaw {
                body: &body,
                content_type: &content_type,
            },
            deadline,
        )
    }

    /// Uploads raw document bytes via `sendDocument` multipart form data.
    pub fn send_document_bytes(&self, media: UploadMedia<'_>, deadline: Instant) -> Result<Value> {
        self.send_multipart(
            MultipartTarget {
                method: "sendDocument",
                field: "document",
                boundary_prefix: "vendetta-file",
            },
            media,
            deadline,
        )
    }

    /// Uploads raw video bytes via `sendVideo` multipart form data.
    pub fn send_video_bytes(&self, media: UploadMedia<'_>, deadline: Instant) -> Result<Value> {
        self.send_multipart(
            MultipartTarget {
                method: "sendVideo",
                field: "video",
                boundary_prefix: "vendetta-video",
            },
            media,
            deadline,
        )
    }

    /// Uploads raw audio bytes via `sendAudio` multipart form data.
    pub fn send_audio_bytes(&self, media: UploadMedia<'_>, deadline: Instant) -> Result<Value> {
        self.send_multipart(
            MultipartTarget {
                method: "sendAudio",
                field: "audio",
                boundary_prefix: "vendetta-audio",
            },
            media,
            deadline,
        )
    }

    fn send_multipart(
        &self,
        target: MultipartTarget<'_>,
        media: UploadMedia<'_>,
        deadline: Instant,
    ) -> Result<Value> {
        let MultipartTarget {
            method,
            field,
            boundary_prefix,
        } = target;
        let UploadMedia {
            chat_id,
            thread_id,
            reply_to_message_id,
            disable_notification,
            disable_content_type_detection,
            caption,
            filename,
            mime,
            bytes,
        } = media;
        ensure!(
            caption.is_none_or(
                |caption| caption.encode_utf16().count() <= 1024 && !caption.contains('\0')
            ),
            "Telegram caption exceeds bounds"
        );
        // Choose a delimiter absent from every untrusted body segment.
        let boundary = format!(
            "{boundary_prefix}-{:016x}",
            RandomState::new().hash_one(0_u8)
        );
        ensure!(
            !bytes
                .windows(boundary.len())
                .any(|part| part == boundary.as_bytes())
                && !caption.is_some_and(|caption| caption.contains(&boundary))
                && !filename.contains(&boundary),
            "Telegram multipart delimiter collision"
        );
        let mut prefix = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"chat_id\"\r\n\r\n{chat_id}\r\n"
        );
        if let Some(thread) = thread_id {
            prefix.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"message_thread_id\"\r\n\r\n{thread}\r\n"
            ));
        }
        if let Some(reply_id) = reply_to_message_id {
            prefix.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"reply_to_message_id\"\r\n\r\n{reply_id}\r\n\
                 --{boundary}\r\nContent-Disposition: form-data; name=\"allow_sending_without_reply\"\r\n\r\ntrue\r\n"
            ));
        }
        if disable_notification {
            prefix.push_str(&format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"disable_notification\"\r\n\r\ntrue\r\n"
            ));
        }
        if disable_content_type_detection {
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
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{filename}\"\r\nContent-Type: {mime}\r\n\r\n"
        ));
        let suffix = format!("\r\n--{boundary}--\r\n");
        let content_type = format!("multipart/form-data; boundary={boundary}");
        self.request_body(
            method,
            RequestBody::Multipart {
                prefix: &prefix,
                bytes,
                suffix: &suffix,
                content_type: &content_type,
            },
            deadline,
        )
    }
}

/// Validates a `getUpdates` result array and enforces Telegram's 100-item batch ceiling.
pub fn parse_updates_batch(result: &Value) -> Result<&[Value]> {
    let updates = result
        .as_array()
        .ok_or_else(|| anyhow!("Telegram returned an invalid update batch"))?;
    ensure!(
        updates.len() <= 100,
        "Telegram returned an oversized update batch"
    );
    Ok(updates.as_slice())
}

/// Extracts a positive `message_id` from a Bot API response object.
pub fn response_message_id(response: &Value) -> Option<i64> {
    response["message_id"].as_i64().filter(|id| *id > 0)
}

/// Decodes a Bot API photo or image-document object into a bounded [`RemotePhoto`].
pub fn remote_photo(file: &Value) -> Option<RemotePhoto> {
    let (id, unique_id, size) = file_reference(file, MAX_IMAGE_BYTES)?;
    Some(RemotePhoto {
        id: id.to_owned(),
        unique_id: unique_id.to_owned(),
        size,
    })
}

/// Decodes a Bot API document/video/audio/animation object into a bounded [`RemoteDocument`].
pub fn remote_document(
    file: &Value,
    default_name: Option<&str>,
    default_mime: Option<&str>,
) -> Option<RemoteDocument> {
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
        file_name: metadata("file_name")?.or_else(|| default_name.map(str::to_owned)),
        mime_type: metadata("mime_type")?.or_else(|| default_mime.map(str::to_owned)),
        kept: false,
        video: false,
    })
}

/// Decodes a Bot API `voice` object into a bounded [`RemoteVoice`].
pub fn remote_voice(file: &Value) -> Option<RemoteVoice> {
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

/// Picks the largest `PhotoSize` object from a Telegram `photo` array by pixel area.
pub fn pick_largest_photo(sizes: &[Value]) -> Option<&Value> {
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
    largest
}

/// Validates and extracts `(file_id, file_unique_id, file_size)` from a Bot API file object.
pub fn file_reference(file: &Value, limit: usize) -> Option<(&str, &str, Option<u64>)> {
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

/// Validates a non-empty opaque identifier without control characters or whitespace.
pub fn opaque(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && !value
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
}

/// Validates a relative `file_path` returned by `getFile` against path traversal.
pub fn valid_file_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-'))
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Validates a Telegram bot username (1..=32 ASCII alphanumeric or underscore bytes).
pub fn valid_username(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Validates a Telegram Bot API token and returns its numeric bot ID prefix.
pub fn token_account(token: &str) -> Result<String> {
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

/// Fails immediately when the shared shutdown signal is set.
pub fn check_stop(stop: &AtomicBool) -> Result<()> {
    if stop.load(Ordering::Relaxed) {
        return Err(stopped());
    }
    Ok(())
}

/// A stop came before the request, or left one that sends nothing: it can be made again.
fn stopped() -> anyhow::Error {
    let refused = Refused {
        retry_after: Some(Duration::ZERO),
    };
    anyhow::Error::new(refused).context("Telegram messaging is stopping")
}

/// The bytes of a file, `limit` at most.
fn fetch(
    request: ureq::RequestBuilder<ureq::typestate::WithoutBody>,
    limit: usize,
) -> Result<Vec<u8>> {
    let mut response = request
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
    if bytes.len() > limit {
        return Err(FileTooBig.into());
    }
    Ok(bytes)
}

/// The status and envelope Telegram answered with.
fn read_answer(
    method: &str,
    response: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<(u16, Value)> {
    // Never retain ureq errors: even their source chains can contain
    // credential URLs or fragments of untrusted response bodies.
    let mut response = response
        .map_err(|_| anyhow!("Telegram {method} transport failure; outcome may be uncertain"))?;
    let status = response.status().as_u16();
    let envelope = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_json()
        .map_err(|_| {
            anyhow!("Telegram {method} invalid or oversized response; outcome may be uncertain")
        })?;
    Ok((status, envelope))
}

/// Sleeps until `deadline`, polling `stop` every [`STOP_INTERVAL`].
pub fn wait_until(deadline: Instant, stop: &AtomicBool) -> Result<()> {
    loop {
        check_stop(stop)?;
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        std::thread::sleep(remaining.min(STOP_INTERVAL));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write as _, net::TcpListener};

    fn test_token() -> String {
        format!("123:{}", "x".repeat(35))
    }

    fn spawn_once(status: u16, body: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = body.to_owned();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        });
        format!("http://{addr}")
    }

    #[test]
    fn token_and_identifier_validators_reject_malformed_inputs() {
        assert_eq!(token_account(&test_token()).unwrap(), "123");
        assert!(token_account("012:xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx").is_err());
        assert!(token_account("123:short").is_err());
        assert!(valid_username("my_bot_1"));
        assert!(!valid_username(""));
        assert!(!valid_username("bad-name"));
        assert!(valid_file_path("photos/file_1.png"));
        assert!(!valid_file_path("../secret"));
        assert!(!valid_file_path("/abs/path"));
        assert!(opaque("abc_123", 10));
        assert!(!opaque("abc 123", 10));
    }

    #[test]
    fn get_me_does_not_require_topics_enabled() {
        let endpoint = spawn_once(
            200,
            r#"{"ok":true,"result":{"id":123,"is_bot":true,"username":"group_bot","has_topics_enabled":false}}"#,
        );
        let client =
            BotClient::for_test(&test_token(), &endpoint, Arc::new(AtomicBool::new(false)))
                .unwrap();
        let identity = client.get_me().unwrap();
        assert_eq!(identity.id, 123);
        assert_eq!(identity.account, "123");
        assert_eq!(identity.username.as_deref(), Some("group_bot"));
        assert!(!identity.has_topics_enabled);
    }

    #[test]
    fn edit_errors_map_to_message_not_modified_and_message_gone() {
        let endpoint = spawn_once(
            400,
            r#"{"ok":false,"error_code":400,"description":"Bad Request: message is not modified"}"#,
        );
        let client =
            BotClient::for_test(&test_token(), &endpoint, Arc::new(AtomicBool::new(false)))
                .unwrap();
        let err = client.request("editMessageText", &json!({})).unwrap_err();
        assert!(err.is::<MessageNotModified>());

        let endpoint = spawn_once(
            400,
            r#"{"ok":false,"error_code":400,"description":"Bad Request: message to edit not found"}"#,
        );
        let client =
            BotClient::for_test(&test_token(), &endpoint, Arc::new(AtomicBool::new(false)))
                .unwrap();
        let err = client.request("editMessageText", &json!({})).unwrap_err();
        assert!(err.downcast_ref::<MessageGone>().is_some());
    }

    #[test]
    fn check_stop_and_wait_until_respect_stop_flag() {
        let stop = Arc::new(AtomicBool::new(false));
        check_stop(&stop).unwrap();
        wait_until(Instant::now() + Duration::from_millis(5), &stop).unwrap();
        stop.store(true, Ordering::Relaxed);
        assert!(check_stop(&stop).is_err());
        assert!(wait_until(Instant::now() + Duration::from_secs(5), &stop).is_err());
    }
}
