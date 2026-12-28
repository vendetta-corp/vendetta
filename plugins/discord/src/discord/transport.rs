//! The Transport impl and the REST layer under it: bounded requests, rate limits, sends, edits, downloads, and image uploads.

use super::attachments::gallery_attachment;
use super::payload::{has_any_controls, prepare_edit};
use super::*;
use vendetta_chat_router::Capabilities;

/// A REST request with its credential, if any, and what is left of its deadline.
fn prepare<B>(
    request: ureq::RequestBuilder<B>,
    authorization: Option<&str>,
    remaining: Duration,
) -> ureq::RequestBuilder<B> {
    let request = match authorization {
        Some(authorization) => request.header("Authorization", authorization),
        None => request,
    };
    request
        .header("User-Agent", "Vendetta (Discord messaging, 0.1)")
        .config()
        .timeout_global(Some(remaining))
        .build()
}

impl Discord {
    fn endpoint(&self) -> &str {
        #[cfg(test)]
        if let Some(endpoint) = &self.endpoint {
            return endpoint;
        }
        "https://discord.com/api/v10"
    }

    pub(super) fn timeout(&self) -> Duration {
        #[cfg(test)]
        {
            self.request_timeout
        }
        #[cfg(not(test))]
        {
            HTTP_TIMEOUT
        }
    }

    pub(super) fn request(
        &self,
        method: &str,
        path: &str,
        payload: Option<&Value>,
        authenticated: bool,
    ) -> Result<Value> {
        self.request_inner(method, path, payload, authenticated, false)
    }

    pub(super) fn request_inner(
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
            let authorization = authenticated.then_some(&*authorization);
            let answer = if method == "GET" {
                let request = prepare(self.agent.get(&url), authorization, remaining);
                // Reads alone are left at a stop: what they would find changed nothing.
                self.cut(move || read_answer(request.call(), missing_status))?
            } else if method == "DELETE" {
                let request = prepare(self.agent.delete(&url), authorization, remaining);
                read_answer(request.call(), missing_status)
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
                let request = prepare(request, authorization, remaining);
                let response = request.send_json(payload.unwrap_or(&Value::Null));
                read_answer(response, missing_status)
            };
            if self.status_mode.get() {
                // Successful rate headers describe only that route's bucket,
                // not a global cooldown. Actual 429 responses are handled below.
                if let Err(error) = &answer
                    && !error.is::<MissingStatus>()
                {
                    let delay = error
                        .downcast_ref::<RateLimited>()
                        .map(|limited| limited.0)
                        .unwrap_or(Duration::from_secs(5));
                    self.defer_status(delay);
                }
                return answer;
            }
            if let Some(result) = self.or_retry(answer, &mut retried, deadline)? {
                return Ok(result);
            }
        }
    }

    /// Runs `request`, one that sends nothing, unless a stop leaves it.
    pub(super) fn cut<T: Send + 'static>(
        &self,
        request: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T> {
        vendetta_http::cut(|| self.stop.load(Ordering::Relaxed), request).ok_or_else(stopped)
    }

    /// The answer, or `None` once a short rate limit is waited out.
    fn or_retry(
        &self,
        answer: Result<Value>,
        retried: &mut Option<Duration>,
        deadline: Instant,
    ) -> Result<Option<Value>> {
        match answer {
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
                if !vendetta_chat_router::sleep_until(Instant::now() + *delay, &self.stop) {
                    return Err(error);
                }
                *retried = Some(*delay);
                Ok(None)
            }
        }
    }
}

/// What Discord answered. With `missing_status`, a 404 is a [`MissingStatus`].
fn read_answer(
    response: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    missing_status: bool,
) -> Result<Value> {
    let mut response =
        response.map_err(|_| anyhow!("Discord transport failure; outcome may be uncertain"))?;
    let status = response.status().as_u16();
    if missing_status && status == 404 {
        return Err(MissingStatus.into());
    }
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

impl Transport for Discord {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            groups_projects: true,
            deletes_unconfirmed: true,
            stop_guards_state: false,
            retries_voice: true,
            takes_files: true,
            gives_again: true,
            ..Capabilities::default()
        }
    }
    fn status_drawing(&self) -> Option<std::sync::Arc<dyn crate::StatusDrawing>> {
        Some(std::sync::Arc::new(crate::presentation::Drawing))
    }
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

    fn set_alerting(&mut self, alerting: bool) {
        self.alerting = alerting;
    }

    fn set_chats(&mut self, chats: &[crate::Chat]) {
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
        let incoming = self.poll_events(offset, destinations, history)?;
        for update in &incoming {
            if let Some(id) = &update.message_id {
                let channel = update.destination.thread.as_ref();
                self.note_newest(channel.unwrap_or(&update.destination.channel), id);
            }
        }
        Ok(incoming)
    }

    /// Its channel still has the message, with the words it has now.
    fn input_lost(&mut self, destination: &Destination, message_id: &str, _: &str) -> Result<Lost> {
        match self.read_again(destination, message_id) {
            Ok(Some(incoming)) => Ok(Lost::Here(Box::new(incoming))),
            Ok(None) => Ok(Lost::Gone),
            Err(error) if error.is::<RejectedScope>() => Ok(Lost::Gone),
            Err(error) => Err(error),
        }
    }

    fn is_newest(&self, destination: &Destination, id: &str) -> Option<bool> {
        let id: u64 = id.parse().ok()?;
        let channel = destination.thread.as_ref().unwrap_or(&destination.channel);
        Some(
            self.newest
                .borrow()
                .get(channel)
                .is_none_or(|newest| *newest <= id),
        )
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

    fn create_group(&mut self, _project: &str, name: &str) -> Result<String> {
        self.create_category(name)
    }

    fn arrange_group(&mut self, group: &str, name: &str, rename: bool, first: bool) -> Result<()> {
        self.arrange_category(group, name, rename, first)
    }

    fn place_first(&mut self, destination: &Destination) -> Result<()> {
        self.place_channel_first(destination)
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
    fn render_styled(&self, text: &crate::StyledText) -> Result<Vec<Rendered>> {
        Ok(rendering::render_styled(text))
    }
    /// The control channel.
    fn root_chat(&self) -> Option<Destination> {
        self.status_root()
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
            // Rebuild only borrowed readers, and only after an explicit confirmed 429.
            let mut body = prefix
                .as_bytes()
                .chain(image.bytes())
                .chain(suffix.as_bytes());
            if let Some(response) = self.or_retry(
                read_answer(
                    request.build().send(ureq::SendBody::from_reader(&mut body)),
                    false,
                ),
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

    fn max_file_bytes(&self) -> Option<u64> {
        Some(self.reply_files.limit())
    }

    fn media_decision(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        path: &std::path::Path,
    ) -> Option<
        std::result::Result<
            vendetta_chat_router::app_wire::BlobRef,
            vendetta_media::video::Refusal,
        >,
    > {
        self.reply_files.decided(anchor, path)
    }

    fn pin_media(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &std::path::Path,
    ) -> std::result::Result<vendetta_chat_router::app_wire::BlobRef, vendetta_media::video::Refusal>
    {
        self.reply_files.pin(anchor, kind, path)
    }

    fn pin_staged_media(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &std::path::Path,
        source: vendetta_chat_router::StagedTemp,
    ) -> std::result::Result<vendetta_chat_router::app_wire::BlobRef, vendetta_media::video::Refusal>
    {
        self.reply_files.pin_staged(anchor, kind, path, source)
    }

    fn record_media_refusal(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        path: &std::path::Path,
        refusal: vendetta_media::video::Refusal,
    ) {
        self.reply_files.record_refusal(anchor, path, refusal);
    }

    fn send_media(
        &mut self,
        destination: &Destination,
        anchor: &str,
        media: &vendetta_chat_router::Attached,
    ) -> Result<()> {
        let file = self.reply_files.read(anchor, &media.blob)?;
        let channel = self.pin(destination, false)?;
        // Discord keeps only these characters of an upload's name.
        let filename: String = file
            .name
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let mut children = Vec::new();
        let label = media.label.as_str();
        if !label.is_empty() && label != file.name && valid_content(label) {
            let parts = rendering::render(label, Format::Plain);
            if let Some(part) = parts.first().filter(|_| parts.len() == 1) {
                children.extend(
                    self.payload(part, false)?["components"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default(),
                );
            }
        }
        children.push(json!({"type": 13, "file": {"url": format!("attachment://{filename}")}}));
        let mut payload = components::message(children).payload;
        payload["attachments"] = json!([{"id": 0, "filename": filename}]);
        self.quiet(&mut payload, &channel);
        let payload = serde_json::to_string(&payload)?;
        let boundary = format!("vendetta-file-{:016x}", RandomState::new().hash_one(0_u8));
        ensure!(
            !file
                .bytes
                .windows(boundary.len())
                .any(|part| part == boundary.as_bytes())
                && !payload.contains(&boundary),
            "Discord file multipart delimiter collision"
        );
        let prefix = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\nContent-Type: application/json\r\n\r\n{payload}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"files[0]\"; filename=\"{filename}\"\r\nContent-Type: {}\r\n\r\n",
            file.mime
        );
        let suffix = format!("\r\n--{boundary}--\r\n");
        let deadline = Instant::now() + FILE_TIMEOUT;
        let mut retried = None;
        loop {
            check_stop(&self.stop)?;
            let remaining = deadline.saturating_duration_since(Instant::now());
            ensure!(
                !remaining.is_zero(),
                "Discord file upload deadline exceeded"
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
                    (prefix.len() + file.bytes.len() + suffix.len()).to_string(),
                )
                .config()
                .timeout_global(Some(remaining));
            let mut body = prefix
                .as_bytes()
                .chain(file.bytes.as_slice())
                .chain(suffix.as_bytes());
            if let Some(response) = self.or_retry(
                read_answer(
                    request.build().send(ureq::SendBody::from_reader(&mut body)),
                    false,
                ),
                &mut retried,
                deadline,
            )? {
                self.check_message(&response, &channel, None)?;
                let attached = response["attachments"]
                    .as_array()
                    .is_some_and(|attachments| {
                        attachments.len() == 1
                            && attachments[0]["filename"].as_str() == Some(filename.as_str())
                            && attachments[0]["size"].as_u64() == Some(file.bytes.len() as u64)
                    });
                ensure!(
                    attached,
                    "Discord file attachment receipt unconfirmed; not retried"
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
            crate::QUESTION_REPLY_PREFIX
        );
        let parts = rendering::render(&content, Format::Plain);
        ensure!(
            parts.len() == 1,
            "Discord reply prompt exceeds message bounds"
        );
        self.send_tracked(destination, &parts[0])
    }
}

fn retry_duration(seconds: f64) -> Option<Duration> {
    (seconds.is_finite() && seconds >= 0.0)
        // Unrepresentable hints stay deferred rather than being shortened.
        .then(|| Duration::try_from_secs_f64(seconds).unwrap_or(Duration::MAX))
}

fn valid_content(value: &str) -> bool {
    !value.contains('\0') && value.encode_utf16().take(MAX_CONTENT + 1).count() <= MAX_CONTENT
}
