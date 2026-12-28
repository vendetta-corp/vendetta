//! What arrives from Discord: Gateway events and history pages decoded into owner input, replies, and callbacks.

use super::attachments::{gallery_attachment, valid_cdn_url};
use super::payload::{
    ControlKind, component_nodes, has_control, native_payload, question_controls,
};
use super::status::canonical_status;
use super::*;

impl Discord {
    pub(super) fn expire_memory(&mut self) {
        let now = Instant::now();
        self.files.retain(|_, file| file.expires > now);
        self.interactions
            .retain(|_, interaction| interaction.expires > now);
        self.views.retain(|_, view| view.expires > now);
        self.view_feedback.retain(|_, expires| *expires > now);
    }

    pub(super) fn content(&mut self, message: &Value, channel: &str, bot: bool) -> Option<Content> {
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

    pub(super) fn decode(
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
            authorized: true,
            ..Incoming::new(destination.clone())
        };
        if interaction {
            if data["type"] != 3
                || event["_vendetta_ack"] != true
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
                || ((question_callback(selected)
                    || retry_callback(selected)
                    || secret_callback(selected))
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
            let id = data["id"].as_str().unwrap_or_default();
            // The same after a restart, so its worker saves it once.
            incoming.request = Some(format!("discord-{id}"));
            incoming.message_id = Some(id.to_owned());
            incoming.text = content.text;
            incoming.photo = content.photo;
            incoming.voice = content.voice;
        }
        Ok(Some(incoming))
    }

    /// The owner's message `id` of `destination`, read once more; none where it is no input now.
    pub(super) fn read_again(
        &mut self,
        destination: &Destination,
        id: &str,
    ) -> Result<Option<Incoming>> {
        ensure!(snowflake(id), "Invalid Discord message ID");
        self.check_destination(destination)?;
        let thread = destination.thread.as_deref();
        let channel = thread.unwrap_or(&destination.channel);
        let path = format!("/channels/{channel}/messages/{id}");
        let mut message = self.request("GET", &path, None, true)?;
        if message["id"] != id || message["channel_id"] != channel {
            return Ok(None);
        }
        if message.get("guild_id").is_none() {
            message["guild_id"] = json!(self.guild);
        }
        // Edited since, it is still the message that was taken.
        message["edited_timestamp"] = Value::Null;
        let event = json!({"t": "MESSAGE_CREATE", "d": message});
        self.decode(&event, destination, false)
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
            history: Some(HistoryCursor {
                destination: destination.clone(),
                message_id,
            }),
            ..Incoming::new(destination.clone())
        }
    }

    pub(super) fn mark_dirty(&mut self, channel: &str) {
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

    pub(super) fn poll_events(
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
}

/// The controls a Discord message may carry and a press may name: what the
/// router sends must be among them, or Discord refuses it.
pub(crate) fn callback_data(value: &str) -> bool {
    status_callback(value)
        || question_callback(value)
        || secret_callback(value)
        || retry_callback(value)
        || dashboard_callback(value)
}

/// A voice failure notice's Retry: `vr:` and 16 hex digits.
pub(super) fn retry_callback(value: &str) -> bool {
    value
        .strip_prefix("vr:")
        .is_some_and(|token| token.len() == 16 && token.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn dashboard_callback(value: &str) -> bool {
    presentation::dashboard_action(value).is_some()
}

pub(super) fn status_callback(value: &str) -> bool {
    let mut parts = value.split(':');
    parts.next() == Some("s")
        && parts
            .next()
            .is_some_and(|token| token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        && matches!(parts.next(), Some("refresh" | "stop"))
        && parts.next().is_none()
}

/// A secret request card's button: `k:`, its 32-hex token, and a scope or
/// `deny`.
pub(super) fn secret_callback(value: &str) -> bool {
    let mut parts = value.split(':');
    parts.next() == Some("k")
        && parts
            .next()
            .is_some_and(|token| token.len() == 32 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        && matches!(
            parts.next(),
            Some("session" | "once" | "project" | "always" | "deny")
        )
        && parts.next().is_none()
}

pub(super) fn question_callback(value: &str) -> bool {
    value.starts_with("q:")
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-'))
}

fn question_prompt(value: &str) -> bool {
    value.starts_with(crate::QUESTION_PREFIX)
        || value.starts_with(crate::QUESTION_REPLY_PREFIX)
        || value.starts_with("Vendetta question\\:\n")
        || value.starts_with("Vendetta question reply\\:\n")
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
