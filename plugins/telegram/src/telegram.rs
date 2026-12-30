//! Telegram `Transport` implementation over `BotClient` and `Inbox`.

use super::{
    Callback, Capabilities, Destination, Format, Incoming, InputOutcome, Lost, RenameOutcome,
    Rendered, ReplyDocument, ReplyPhoto, ReplyText, TelegramSettings, Transport, inbox::Inbox,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::AtomicBool, mpsc},
    thread,
    time::{Duration, Instant},
};
use vendetta_media::{
    Image, MAX_DOCUMENT_BYTES, MAX_IMAGE_BYTES, RemoteDocument, RemotePhoto, RemoteVoice,
};
use vendetta_telegram_bot::api::{
    self, BotClient, FILE_TIMEOUT, FileTooBig, MAX_CALLBACK_ID, MAX_REPLY_FILE_BYTES,
    MAX_VOICE_DOWNLOAD, MessageNotModified, RequestBody, STOP_INTERVAL, check_stop, opaque,
};
#[cfg(test)]
use vendetta_telegram_bot::api::{MAX_FILE_ID, MAX_RESPONSE, MAX_VOICE_REFERENCE};
use vendetta_transcription::{Audio, MAX_AUDIO_BYTES};

/// How many updates may come after a message Telegram keeps for us: a poll answers with 100.
const KEPT: i64 = 50;
/// How long a poll that gave only such messages again takes.
const KEPT_PAUSE: Duration = Duration::from_secs(1);

#[path = "rendering.rs"]
mod rendering;

fn map_api_error(error: anyhow::Error) -> anyhow::Error {
    if let Some(refused) = error.downcast_ref::<api::Refused>() {
        return anyhow::Error::new(super::Refused {
            retry_after: refused.retry_after,
        })
        .context(error.to_string());
    }
    if error.downcast_ref::<api::MessageGone>().is_some() {
        return anyhow::Error::new(super::MessageGone).context(error.to_string());
    }
    error
}

pub(crate) struct Telegram {
    client: BotClient,
    owner: String,
    username: Option<String>,
    owner_id: i64,
    inbox: Option<Arc<Inbox>>,
    /// A long poll left running when core events cut the wait short. Telegram
    /// confirms updates only by a later offset, so its reply stays valid and
    /// is never re-requested concurrently.
    inflight: Option<mpsc::Receiver<Result<Value>>>,
    /// The messages not saved by their worker yet, by sequence (`Transport::keep`).
    owed: Vec<i64>,
    /// Those, and what the last poll gave: what `input_lost` gives again.
    kept: Vec<Incoming>,
    /// A poll was answered: `kept` has all that Telegram still gives.
    looked: bool,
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
}

impl Telegram {
    pub(crate) fn connect(settings: &TelegramSettings, stop: Arc<AtomicBool>) -> Result<Self> {
        check_stop(&stop)?;
        ensure!(
            settings.owner_id > 0,
            "Telegram owner must be a positive numeric user ID"
        );
        let token = settings.token.load(&stop)?;
        #[cfg(test)]
        if let Ok(api) = std::env::var("VENDETTA_CHAT_SAVED_API") {
            return Self::connect_for_test(settings, stop, &api, &token);
        }
        let mut client = Self::new(BotClient::new(token, stop)?, settings.owner_id)?;
        client.verify_identity()?;
        Ok(client)
    }

    fn new(client: BotClient, owner_id: i64) -> Result<Self> {
        ensure!(
            owner_id > 0,
            "Telegram owner must be a positive numeric user ID"
        );
        Ok(Self {
            client,
            owner: owner_id.to_string(),
            owner_id,
            username: None,
            inbox: None,
            inflight: None,
            owed: Vec::new(),
            kept: Vec::new(),
            looked: false,
            muted: HashSet::new(),
            quiet: false,
            alerting: false,
            newest: Default::default(),
            files: crate::linked_files::LinkedFiles::new(MAX_REPLY_FILE_BYTES),
        })
    }

    #[cfg(test)]
    pub(crate) fn connect_for_test(
        settings: &TelegramSettings,
        stop: Arc<AtomicBool>,
        api_base: &str,
        token: &str,
    ) -> Result<Self> {
        let mut client = Self::new(
            BotClient::for_test(token, api_base, stop)?,
            settings.owner_id,
        )?;
        client.verify_identity()?;
        Ok(client)
    }

    fn verify_identity(&mut self) -> Result<()> {
        let identity = self.client.get_me().map_err(map_api_error)?;
        ensure!(
            identity.has_topics_enabled,
            "Enable private-chat topics for the Telegram bot before starting messaging"
        );
        self.username = identity.username;
        Ok(())
    }

    fn request(&self, method: &'static str, payload: &Value) -> Result<Value> {
        self.request_body(method, RequestBody::Json(payload), self.client.deadline())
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
        let result = self
            .client
            .request_body_with_retry(method, body, deadline, allow_retry)
            .map_err(map_api_error)?;
        self.note_sent_messages(method, &result);
        Ok(result)
    }

    fn note_sent_messages(&self, method: &str, result: &Value) {
        if method.starts_with("send") {
            for message in result
                .as_array()
                .map_or(std::slice::from_ref(result), Vec::as_slice)
            {
                if let Some(id) = message["message_id"].as_i64() {
                    let thread = message["message_thread_id"]
                        .as_i64()
                        .map(|id| id.to_string());
                    self.note_newest(thread, id);
                }
            }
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

    /// Where a poll begins: at the oldest message still owed, as a later offset would have Telegram
    /// forget it. One that `KEPT` updates have passed is let go, so that no chat holds up another.
    fn poll_from(&self, offset: Option<i64>) -> Option<i64> {
        let offset = offset?;
        let near = |sequence: &i64| *sequence < offset && offset - sequence <= KEPT;
        let oldest = self.owed.iter().copied().filter(near).min();
        Some(oldest.unwrap_or(offset))
    }

    /// The updates of a poll that are new to `offset`; the owed ones before it are kept.
    fn take_updates(&mut self, result: &Value, offset: Option<i64>) -> Result<Vec<Incoming>> {
        let updates = self.decode_updates(result)?;
        self.looked = true;
        for update in &updates {
            let known = |kept: &Incoming| kept.sequence == update.sequence;
            if !self.kept.iter().any(known) {
                self.kept.push(update.clone());
            }
        }
        let new = |update: &Incoming| offset.is_none_or(|offset| update.sequence >= offset);
        Ok(updates.into_iter().filter(new).collect())
    }

    fn decode_updates(&self, result: &Value) -> Result<Vec<Incoming>> {
        let updates = api::parse_updates_batch(result)?;
        let mut incoming = updates
            .iter()
            .map(|update| decode_update(update, self.owner_id, self.client.account()))
            .collect::<Result<Vec<_>>>()?;
        incoming.sort_by_key(|update| update.sequence);
        for update in &incoming {
            if let Some(id) = update.message_id.as_deref().and_then(|id| id.parse().ok()) {
                self.note_newest(update.destination.thread.clone(), id);
            }
        }
        Ok(incoming)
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
            gives_again: true,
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
        self.client.account()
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

    fn keep(&mut self, owed: &[i64]) {
        self.owed = owed.to_vec();
        self.kept.retain(|update| owed.contains(&update.sequence));
    }

    fn input_lost(&mut self, destination: &Destination, message_id: &str, _: &str) -> Result<Lost> {
        let kept = self.kept.iter().find(|update| {
            update.destination == *destination && update.message_id.as_deref() == Some(message_id)
        });
        match kept {
            Some(update) => Ok(Lost::Here(Box::new(update.clone()))),
            None if self.looked => Ok(Lost::Gone),
            None => bail!("Telegram was not asked yet"),
        }
    }

    fn poll(
        &mut self,
        offset: Option<i64>,
        _destinations: &[Destination],
        _history: &[super::HistoryCursor],
    ) -> Result<Vec<Incoming>> {
        if let Some(offset) = offset {
            // Negative offsets explicitly discard Telegram's pending queue.
            ensure!(
                offset >= 0,
                "Telegram polling offset must not discard pending updates"
            );
        }
        let Some(inbox) = self.inbox.clone() else {
            let result = self
                .client
                .get_updates(self.poll_from(offset), 2, 100, &[])
                .map_err(map_api_error)?;
            return self.take_updates(&result, offset);
        };
        let from = self.poll_from(offset);
        let receiver = match self.inflight.take() {
            Some(receiver) => receiver,
            None => {
                let poller = self.client.clone_client()?;
                let (sender, receiver) = mpsc::channel();
                let notify = inbox.clone();
                let offset = from;
                thread::Builder::new()
                    .name("telegram-poll".into())
                    .spawn(move || {
                        let _ = sender.send(poller.get_updates(offset, 2, 100, &[]));
                        notify.notify();
                    })?;
                receiver
            }
        };
        let mut seen = inbox.generation();
        loop {
            match receiver.try_recv() {
                Ok(result) => {
                    let result = result.map_err(map_api_error)?;
                    let updates = self.take_updates(&result, offset)?;
                    // Telegram answers at once while it keeps an update for us.
                    if updates.is_empty() && from != offset {
                        inbox.wait(seen, KEPT_PAUSE);
                    }
                    return Ok(updates);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    bail!("Telegram update poll ended without a reply")
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
            if inbox.has_events() {
                self.inflight = Some(receiver);
                return Ok(Vec::new());
            }
            check_stop(self.client.stop())?;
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
                self.client.deadline(),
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
        let _ = self.destination(destination, false)?;
        let id = message_id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0 && !message_id.starts_with(['0', '+']))
            .ok_or_else(|| anyhow!("Invalid Telegram message ID"))?;
        let emoji = match outcome {
            InputOutcome::Accepted => "\u{1f44d}",
            InputOutcome::Rejected => "\u{1f44e}",
        };
        self.client
            .set_message_reaction(self.owner_id, id, emoji, false)
            .map_err(map_api_error)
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
            fields.keys().all(|key| matches!(
                key.as_str(),
                "text" | "entities" | "link_preview_options" | "reply_markup"
            )) && message.payload["entities"].is_array()
                && message.payload["link_preview_options"] == json!({"is_disabled": true}),
            "A Telegram edit must use rendered entities without previews"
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
        let mut payload = json!({
            "chat_id": self.owner_id,
            "message_id": id,
            "text": text,
            "entities": message.payload["entities"],
            "link_preview_options": {"is_disabled": true},
        });
        if let Some(markup) = message.payload.get("reply_markup") {
            payload["reply_markup"] = inline_keyboard(markup)?;
        }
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
        Image::from_bytes(
            self.client
                .download_file(
                    &photo.id,
                    &photo.unique_id,
                    photo.size,
                    MAX_IMAGE_BYTES,
                    true,
                )
                .map_err(map_api_error)?,
        )
    }

    fn download_document(&mut self, document: &RemoteDocument) -> Result<Vec<u8>> {
        self.client
            .download_file(
                &document.id,
                &document.unique_id,
                document.size,
                MAX_DOCUMENT_BYTES,
                true,
            )
            .map_err(map_api_error)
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
            .client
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
                None => map_api_error(error),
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
        let thread_id = payload["message_thread_id"].as_i64();
        let silent = self.silent(destination);
        let filename = format!("image.{}", image.extension());
        let result = if image.photo_compatible() {
            self.client
                .send_photo_bytes(vendetta_telegram_bot::api::UploadMedia {
                    chat_id: self.owner_id,
                    thread_id,
                    reply_to_message_id: None,
                    disable_notification: silent,
                    disable_content_type_detection: false,
                    caption,
                    filename: &filename,
                    mime: image.mime(),
                    bytes: image.bytes(),
                })
        } else {
            // Keep non-photo WebP files as documents, not automatically detected stickers.
            self.client.send_document_bytes(
                vendetta_telegram_bot::api::UploadMedia {
                    chat_id: self.owner_id,
                    thread_id,
                    reply_to_message_id: None,
                    disable_notification: silent,
                    disable_content_type_detection: true,
                    caption,
                    filename: &filename,
                    mime: image.mime(),
                    bytes: image.bytes(),
                },
                self.client.deadline(),
            )
        }
        .map_err(map_api_error)?;
        self.note_sent_messages("send", &result);
        self.check_sent(&result, &payload)
    }

    fn max_file_bytes(&self) -> Option<u64> {
        Some(self.files.limit())
    }

    fn media_decision(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        path: &std::path::Path,
    ) -> Option<std::result::Result<crate::app_wire::BlobRef, vendetta_media::video::Refusal>> {
        self.files.decided(anchor, path)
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

    fn pin_staged_media(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &std::path::Path,
        source: crate::StagedTemp,
    ) -> std::result::Result<crate::app_wire::BlobRef, vendetta_media::video::Refusal> {
        self.files.pin_staged(anchor, kind, path, source)
    }

    fn record_media_refusal(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        path: &std::path::Path,
        refusal: vendetta_media::video::Refusal,
    ) {
        self.files.record_refusal(anchor, path, refusal);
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
        let result = self
            .client
            .send_document_bytes(
                vendetta_telegram_bot::api::UploadMedia {
                    chat_id: self.owner_id,
                    thread_id: payload["message_thread_id"].as_i64(),
                    reply_to_message_id: None,
                    disable_notification: self.silent(destination),
                    disable_content_type_detection: false,
                    caption,
                    filename: &file.name,
                    mime: &file.mime,
                    bytes: &file.bytes,
                },
                Instant::now() + FILE_TIMEOUT,
            )
            .map_err(map_api_error)?;
        self.note_sent_messages("send", &result);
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

/// The id a message is saved under, the same whenever Telegram gives it: an album's members share
/// theirs.
fn request_of(account: &str, message: &Value) -> Option<String> {
    let chat = message["chat"]["id"].as_i64()?;
    let request = match message.get("media_group_id") {
        Some(group) => format!("telegram-{account}-{chat}-g{}", group.as_str()?),
        None => format!(
            "telegram-{account}-{chat}-{}",
            message["message_id"].as_i64()?
        ),
    };
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
    (request.len() <= 64 && request.bytes().all(plain)).then_some(request)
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
        incoming.request = request_of(account, message);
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
        incoming.request = request_of(account, message);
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
                api::pick_largest_photo(sizes)?
            } else {
                let document = document?;
                if !matches!(
                    document["mime_type"].as_str(),
                    Some("image/jpeg" | "image/png" | "image/webp")
                ) {
                    return Some(MessageContent {
                        text: caption,
                        document: Some(api::remote_document(document, None, None)?),
                        ..Default::default()
                    });
                }
                document
            };
            Some(MessageContent {
                text: caption,
                photo: Some(api::remote_photo(file)?),
                ..Default::default()
            })
        }
        _ => None,
    }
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
    api::remote_voice(file)
}

fn callback_data(data: &str) -> bool {
    !data.is_empty() && data.len() <= 64 && !data.chars().any(char::is_control)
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

#[cfg(test)]
mod tests;
