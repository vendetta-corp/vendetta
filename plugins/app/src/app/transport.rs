//! The router's `Transport` on the app: connecting to the hub, rendering,
//! delivering, and editing messages, and polling owner input.
use super::*;
use vendetta_chat_router::Capabilities;
use vendetta_protocol::rpc::conversation::GivenRow;

impl App {
    pub(crate) fn connect(
        settings: &crate::AppSettings,
        options: &crate::app_server::Options,
        stop: Arc<AtomicBool>,
    ) -> Result<Self> {
        let service = match SERVICE.get() {
            Some(service) => service.clone(),
            None => {
                if crate::app_server::coordinator::own_app() {
                    names::repair(&options.directory, &options.control)?;
                }
                let hub = Arc::new(Hub::open(options.directory.clone())?);
                crate::app_server::start(settings, options, hub.clone(), stop.clone())?;
                // Conversions a restart cut off go on.
                convert::resume(&hub);
                let service = Arc::new(Service { hub });
                SERVICE.get_or_init(|| service).clone()
            }
        };
        let mut app = Self::with_hub(service.hub.clone(), stop);
        app.web = settings.web_client();
        Ok(app)
    }

    pub(crate) fn with_hub(hub: Arc<Hub>, stop: Arc<AtomicBool>) -> Self {
        let own_alone = hub.lock().own_alone;
        Self {
            hub,
            own_alone,
            stop,
            inbox: None,
            pages: pages_directory(),
            web: None,
            quiet: false,
            routine: false,
            flagged: false,
            alerting: false,
            note: false,
            record: None,
            backfilled: Backfilled::default(),
            videos: HashMap::new(),
            tracks: HashMap::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_web(mut self, url: &str, web_address: Option<&str>) -> Self {
        self.web = vendetta_protocol::WebClient::new(url, web_address);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_pages(mut self, directory: PathBuf) -> Self {
        self.hub.lock().pages = directory.clone();
        self.pages = directory;
        self
    }

    pub(super) fn topic_key(destination: &Destination) -> Result<Option<String>> {
        ensure!(destination.channel == CHANNEL, "Not an app destination");
        Ok(destination.thread.clone())
    }

    /// The toast answering a press, to the connection that pressed; a
    /// `warning` one says the press did nothing, or its outcome is unknown.
    fn toast(&mut self, id: &str, text: &str, warning: bool) -> Result<()> {
        let mut state = self.hub.lock();
        let connection = state.callbacks.remove(id).context("Unknown app callback")?;
        let mut payload = json!({"type": "toast", "callback": id, "text": text});
        if warning {
            payload["warning"] = json!(true);
        }
        state.direct.push(Direct {
            connection,
            payload,
        });
        state.wakers.wake();
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    /// A message's buttons go; a question menu stays a card, marked
    /// resolved, an approval says it closed, and with `answerable` both say
    /// how they can still be answered. For one issued before a restart,
    /// which clients may still show with its buttons, they hear it.
    fn cleared(
        &mut self,
        destination: &Destination,
        message_id: &str,
        answerable: Option<wire::Answerable>,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let mut frame = json!({"type": "buttons_cleared", "topic": topic, "id": message_id});
        if let Some(answerable) = &answerable {
            frame["answerable"] = serde_json::to_value(answerable)?;
        }
        let Some(current) = state.message_mut(&topic, message_id) else {
            state.issued(message_id).context("Unknown app message")?;
            state.emit(frame);
            drop(state);
            self.hub.changed.notify_all();
            return Ok(());
        };
        if std::mem::take(&mut current.buttons).is_empty() {
            return Ok(());
        }
        if let Some(question) = current.question.as_mut() {
            question.resolved = true;
            if answerable.is_some() {
                question.answerable.clone_from(&answerable);
            }
        }
        if let Some(approval) = current.approval.as_mut() {
            approval
                .decision
                .get_or_insert(wire::ApprovalDecision::Closed);
            if answerable.is_some() {
                approval.answerable.clone_from(&answerable);
            }
        }
        // A secret request's card that loses its buttons ended.
        if let Some(secret) = current.secret.as_mut() {
            secret.command = None;
            secret.decision.get_or_insert(wire::SecretDecision {
                state: wire::SecretState::Closed,
                scope: None,
                vault: None,
            });
        }
        state.emit(frame);
        // Answered: its notice is stale on every device.
        state.clear_notices(vec![crate::apns::Cleared {
            topic: topic.clone(),
            upto: None,
            message: Some(message_id.to_owned()),
        }]);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    /// Validate an exact bound destination and return its topic key.
    pub(super) fn check(state: &State, destination: &Destination) -> Result<Option<String>> {
        let topic = Self::topic_key(destination)?;
        ensure!(
            state.destination(topic.as_deref()).as_ref() == Some(destination),
            "Unknown or deleted app topic"
        );
        Ok(topic)
    }

    fn deliver(&mut self, destination: &Destination, message: &Rendered) -> Result<String> {
        let mut state = self.hub.lock_within(SEND_WAIT)?;
        let topic = Self::check(&state, destination)?;
        let id = state.next_id().to_string();
        let mut body = wire::Message::new(
            id.clone(),
            topic.clone(),
            Sender::Agent,
            crate::app_devices::now_ms(),
            Kind::Text,
            String::new(),
        );
        content(&message.payload)?.apply(&mut body);
        body.anchor = message.payload["anchor"]
            .as_str()
            .filter(|anchor| valid_anchor(anchor))
            .map(str::to_owned);
        // A muted chat's messages never count unread or push, but for an
        // approval, which only the owner answers.
        body.quiet = self.note
            || (!self.alerting && topic.as_deref().is_some_and(|id| state.chat_muted(id)));
        // Opened later, one kept elsewhere has this chat too.
        let mut delivered: Vec<String> = message.payload["pages_elsewhere"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|page| Some(page.as_str()?.to_owned()))
            .collect();
        for path in message.payload["pages"].as_array().into_iter().flatten() {
            let Some(page) = path
                .as_str()
                .and_then(|path| read_page(Path::new(path), &self.pages))
            else {
                continue;
            };
            let blob = page_blob_id(&page);
            let size = page.bytes.len();
            state.add_blob(
                blob.clone(),
                Blob {
                    bytes: Arc::new(page.bytes),
                    mime: "text/html".into(),
                    owner: false,
                    topic: topic.clone(),
                    file_name: Some(page.name.clone()),
                    duration: None,
                },
            )?;
            delivered.push(page.name.clone());
            body.blobs.push(wire::BlobRef {
                id: blob,
                mime: "text/html".into(),
                size: size as u32,
                width: None,
                height: None,
                file_name: Some(page.name),
                duration: None,
                subtitles: Vec::new(),
                duration_ms: None,
                frame_rate: None,
            });
        }
        if !delivered.is_empty() {
            for page in &delivered {
                state.page_seen(page, topic.as_deref());
            }
            // Only `open` reads it; the reply goes either way.
            let _ = state.save();
        }
        if !self.quiet {
            notify_as(&mut state, &body, self.alerting, self.flagged);
        } else {
            // Judged before marking: a reply that would have pushed.
            if let Some(line) = quiet_turn_skip(&state, &body) {
                eprintln!("{line}");
            }
            // Whatever a quiet turn sends but an alert stays out of unread; a
            // team update's final reply is routine, which clients fold with
            // the update that started it. A quiet schedule's is not.
            if !self.alerting {
                body.quiet = true;
            }
            if self.routine && is_final_reply(&body, self.note, self.alerting) {
                body.routine = true;
            }
        }
        let record = self.record.as_ref();
        body.copy_of =
            record.map(|record| history::history_id(record.ts_ms, record.key).to_string());
        if let Some(record) = record
            && let Some(source) = &record.source
        {
            body.sources = vec![source.clone()];
            body.said = vec![record.ts_ms];
        }
        state.push_message(body);
        drop(state);
        self.hub.changed.notify_all();
        Ok(id)
    }

    /// Changes what is held of a chat's history, and tells the apps when that changed what they
    /// show.
    fn with_histories(
        &self,
        destination: &Destination,
        change: impl FnOnce(&mut State, &str) -> bool,
    ) {
        let mut state = self.hub.lock();
        if let Ok(Some(topic)) = Self::check(&state, destination)
            && change(&mut state, &topic)
        {
            drop(state);
            self.hub.changed.notify_all();
        }
    }
}

/// A rendered payload's content, including router-injected buttons.
pub(super) struct Content {
    text: String,
    format: TextFormat,
    bold: Vec<[u32; 2]>,
    responses: Vec<String>,
    thinking: Vec<u32>,
    sources: Vec<String>,
    said: Vec<i64>,
    edits: Vec<wire::LiveEdit>,
    edits_link: Option<String>,
    progress: Option<wire::Progress>,
    progress_update: Option<wire::ProgressUpdate>,
    buttons: Vec<Vec<wire::Button>>,
    question: Option<wire::Question>,
    answered: Option<wire::Answered>,
    approval: Option<wire::Approval>,
    secret: Option<wire::SecretCard>,
    /// The tool call a card asks for, by its key.
    call: Option<String>,
}

impl Content {
    /// Replaces the message's content; like a platform text edit, content
    /// without buttons removes them.
    fn apply(self, message: &mut wire::Message) {
        message.text = self.text;
        message.format = self.format;
        message.bold = self.bold;
        message.responses = self.responses;
        message.thinking = self.thinking;
        // Only a running turn's text names its rows itself; a reply's and a card's stay.
        if message.format == TextFormat::Progress {
            message.sources = self.sources;
            message.said = self.said;
        }
        if self.call.is_some() {
            message.call = self.call;
        }
        message.edits = self.edits;
        message.edits_link = self.edits_link;
        message.progress = self.progress;
        message.progress_update = self.progress_update;
        message.buttons = self.buttons;
        message.question = self.question;
        message.answered = self.answered;
        message.approval = self.approval;
        message.secret = self.secret;
    }
}

pub(super) fn content(payload: &Value) -> Result<Content> {
    let mut text = payload["text"]
        .as_str()
        .context("App message without text")?
        .to_owned();
    let format = match payload["format"].as_str().unwrap_or("plain") {
        "plain" => TextFormat::Plain,
        "markdown" => TextFormat::Markdown,
        "question" => TextFormat::Question,
        "progress" => TextFormat::Progress,
        "progress_card" => TextFormat::ProgressCard,
        "progress_update" => TextFormat::ProgressUpdate,
        "styled" => TextFormat::Styled,
        _ => bail!("Unknown app message format"),
    };
    // Each response of a running turn shows as its own message.
    let responses = if format == TextFormat::Progress
        && text.contains([
            '\u{2029}',
            vendetta_protocol::THINKING,
            vendetta_protocol::SOURCE_MARK,
            vendetta_chat_router::app_wire::EDIT_MARK,
        ]) {
        wire::responses(&std::mem::take(&mut text))
    } else {
        wire::Responses::default()
    };
    let parse = |key: &str| -> Result<Option<Value>> { Ok(payload.get(key).cloned()) };
    let mut buttons = Vec::new();
    if let Some(rows) = payload["reply_markup"]["inline_keyboard"].as_array() {
        let mut count = 0;
        for row in rows {
            let mut out = Vec::new();
            for button in row.as_array().context("Invalid app button row")? {
                let text = button["text"].as_str().context("Invalid app button")?;
                let data = button["callback_data"]
                    .as_str()
                    .context("Invalid app button")?;
                ensure!(
                    !text.is_empty() && text.len() <= 256 && !data.is_empty() && data.len() <= 128,
                    "Invalid app button"
                );
                out.push(wire::Button {
                    text: text.into(),
                    data: data.into(),
                    role: wire::button_role(text, data),
                });
                count += 1;
            }
            buttons.push(out);
        }
        ensure!(count <= MAX_BUTTONS, "Too many app buttons");
    }
    Ok(Content {
        text,
        format,
        bold: parse("bold")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid bold ranges")?
            .unwrap_or_default(),
        responses: responses.responses,
        thinking: responses.thinking,
        sources: responses.sources,
        said: responses.said,
        edits: parse("edits")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid live edits")?
            .unwrap_or_default(),
        edits_link: payload["edits_link"].as_str().map(str::to_owned),
        progress: parse("progress")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid Progress card")?,
        progress_update: parse("progress_update")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid Progress update")?,
        buttons,
        question: parse("question")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid question card")?,
        answered: parse("answered")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid answer card")?,
        approval: parse("approval")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid approval card")?,
        secret: parse("secret")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid secret card")?,
        call: payload["call"].as_str().map(str::to_owned),
    })
}

/// What the owner wrote, from a prompt as Vendetta delivered it: without the
/// reply context, file delivery notes, and album framing messaging adds.
/// None when nothing of the owner's own text is left. Text sent from a page
/// comes with the page's title.
pub(super) fn owner_text(prompt: &str) -> Option<(String, Option<String>)> {
    // An empty current message can reach here without its final newline.
    const CURRENT: &str = "\n\nCurrent message:";
    let prompt = crate::app::without_marker(prompt);
    let prompt = match prompt.rfind(CURRENT) {
        Some(at)
            if matches!(
                prompt[at + CURRENT.len()..].chars().next(),
                None | Some('\n')
            ) =>
        {
            prompt[at + CURRENT.len()..]
                .strip_prefix('\n')
                .unwrap_or("")
        }
        _ => prompt,
    };
    let (page, prompt) = match from_page(prompt) {
        Some((title, text)) => (Some(title), text),
        None => (None, prompt),
    };
    let mut kept = Vec::new();
    for paragraph in prompt.split("\n\n") {
        let paragraph = paragraph.trim_matches('\n');
        if paragraph.starts_with(vendetta_protocol::PHOTO_FILE_LEAD)
            || paragraph.starts_with("Messaging document delivered")
        {
            continue;
        }
        let mut lines = Vec::new();
        for line in paragraph.lines() {
            if let Some(rest) = line.strip_prefix("Album member ")
                && let Some((_, caption)) = rest.split_once(" caption (quoted): ")
            {
                if let Ok(caption) = serde_json::from_str::<String>(caption)
                    && !caption.trim().is_empty()
                {
                    lines.push(caption);
                }
            } else if !(line.starts_with("Member ")
                && line.contains(" replied-to image caption (quoted): ")
                || line.starts_with("Album member ")
                    && (line.contains(" replied-to voice (transcribed")
                        || line.contains(" replied-to message from ")))
            {
                lines.push(line.to_owned());
            }
        }
        let paragraph = lines.join("\n");
        if !paragraph.trim().is_empty() {
            kept.push(paragraph);
        }
    }
    let text = kept.join("\n\n").trim().to_owned();
    (!text.is_empty()).then_some((text, page))
}

/// Split long Markdown at line boundaries, never inside a code fence.
pub(super) fn chunks(text: &str, limit: usize) -> Vec<String> {
    // Like the other transports, empty text renders to no message at all.
    if text.trim().is_empty() {
        return Vec::new();
    }
    if text.encode_utf16().count() <= limit {
        return vec![text.to_owned()];
    }
    let mut out = Vec::new();
    let mut current = String::new();
    let mut units = 0;
    let mut fence: Option<String> = None;
    for line in text.split_inclusive('\n') {
        let line_units = line.encode_utf16().count();
        if units + line_units > limit && !current.is_empty() {
            if let Some(open) = &fence {
                current.push_str("```\n");
                out.push(std::mem::take(&mut current));
                current.push_str(open);
                current.push('\n');
            } else {
                out.push(std::mem::take(&mut current));
            }
            units = current.encode_utf16().count();
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            fence = match fence {
                Some(_) => None,
                None => Some(trimmed.trim_end().to_owned()),
            };
        }
        // A single overlong line is hard-split at character boundaries.
        if line_units > limit {
            let mut piece = String::new();
            let mut piece_units = 0;
            for ch in line.chars() {
                if piece_units + ch.len_utf16() > limit {
                    out.push(std::mem::take(&mut piece));
                    piece_units = 0;
                }
                piece.push(ch);
                piece_units += ch.len_utf16();
            }
            current.push_str(&piece);
            units = piece_units;
            continue;
        }
        current.push_str(line);
        units += line_units;
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

impl Transport for App {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            explains_rejections: true,
            shows_status_notices: false,
            groups_projects: true,
            owner_chat: true,
            shows_tasks: true,
            opens_chats: true,
            // Chats are ordered by their messages, and the app shows exited agents apart.
            silent_renames: true,
            question_cards: true,
            holds_alerts: true,
            // The owner's own paired devices answer permission dialogs, and the
            // dialogs a terminal shows that its bridge did not raise.
            approval_buttons: true,
            secret_cards: true,
            native_references: true,
            takes_media: true,
            takes_files: true,
            shows_pages: true,
            progress_follows_input: true,
            wants_history: true,
            // Messages live in the hub's memory; the apps read history from transcripts.
            shows_from_memory: true,
            away_from_worker: crate::app_server::coordinator::own_app(),
            own_alone: self.own_alone,
            ..Capabilities::default()
        }
    }
    fn topic_word(&self) -> &'static str {
        "chat"
    }
    fn platform(&self) -> &str {
        "app"
    }

    fn live_activities(&mut self, activities: &[(crate::router::LiveListed, Option<Destination>)]) {
        self.set_live(activities);
    }

    fn live_status(&mut self, source: &crate::router::StatusSource) {
        self.set_lanes(source);
    }

    fn root_chat(&self) -> Option<Destination> {
        self.hub.lock().destination(None)
    }

    /// Chats keep their messages in memory: after a restart the hub holds none
    /// it sent before.
    fn shows_message(&self, destination: &Destination, id: &str) -> Option<bool> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination).ok()?;
        Some(state.message_mut(&topic, id).is_some())
    }

    fn shows_any(&self, destination: &Destination) -> Option<bool> {
        let state = self.hub.lock();
        let topic = Self::check(&state, destination).ok()?;
        Some(state.messages.get(&topic).is_some_and(|messages| {
            messages
                .iter()
                .any(|message| !message.history && message.from == wire::Sender::Agent)
        }))
    }

    fn account(&self) -> &str {
        ACCOUNT
    }

    fn owner(&self) -> &str {
        OWNER
    }

    fn poll(
        &mut self,
        offset: Option<i64>,
        _destinations: &[Destination],
        _history: &[HistoryCursor],
    ) -> Result<Vec<crate::Incoming>> {
        let mut deadline = Instant::now() + POLL_WAIT;
        // Read first: input or an event from here on ends the wait below.
        let seen = self.inbox.as_ref().map(|inbox| inbox.generation());
        self.hub.dispatch_queued();
        let mut state = self.hub.lock();
        // After a restart, sends the router took are done and those lost with
        // the memory they waited in are forgotten.
        if !state.sends_settled {
            state.sends_settled = true;
            state.settle_sends(offset);
        }
        let seq = state.seq;
        state.watch_pins();
        state.lifecycle_sweep(crate::app_devices::now_ms());
        for (topic, folder) in state.clean_checks() {
            // Off the lock: git may be slow, and each check is bounded.
            let hub = self.hub.clone();
            std::thread::spawn(move || {
                let clean = super::lifecycle::has_uncommitted(&folder).map(|dirty| !dirty);
                hub.lock().set_clean(&topic, clean);
            });
        }
        if state.seq != seq {
            self.hub.changed.notify_all();
        }
        loop {
            if let Some(offset) = offset {
                let before = state.incoming.len();
                // The router durably consumed everything below its offset.
                let consumed: Vec<String> = state
                    .incoming
                    .iter()
                    .filter(|update| update.sequence < offset)
                    .filter_map(|update| update.message_id.clone())
                    .collect();
                state.incoming.retain(|update| update.sequence >= offset);
                if state.incoming.len() != before {
                    state.settle_sends(Some(offset));
                    for id in consumed {
                        state.emit(json!({"type": "delivered", "id": id}));
                    }
                    self.hub.changed.notify_all();
                }
            }
            if !state.incoming.is_empty() {
                return Ok(state.incoming.iter().cloned().collect());
            }
            if self.stop.load(Ordering::Acquire)
                || self.inbox.as_ref().is_some_and(|inbox| inbox.has_events())
            {
                return Ok(Vec::new());
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(Vec::new());
            }
            state = match (&self.inbox, seen) {
                (Some(inbox), Some(seen)) => {
                    drop(state);
                    if inbox.wait(seen, deadline - now) != seen {
                        // Whatever it was, the router looks at it next.
                        deadline = now;
                    }
                    self.hub.lock()
                }
                _ => {
                    self.hub
                        .changed
                        .wait_timeout(state, deadline - now)
                        .unwrap_or_else(|poison| poison.into_inner())
                        .0
                }
            };
        }
    }

    fn input_lost(
        &mut self,
        destination: &Destination,
        message_id: &str,
        request: &str,
    ) -> Result<vendetta_chat_router::Lost> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        Ok(match state.send_lost(request, message_id, &topic) {
            true => vendetta_chat_router::Lost::Asked,
            false => vendetta_chat_router::Lost::Gone,
        })
    }

    fn set_inbox(&mut self, inbox: Arc<Inbox>) {
        self.hub.set_router(inbox.clone());
        // What a router before this one left untaken: this one says anew what waits.
        let left: Vec<_> = {
            let state = self.hub.lock();
            let incoming = state.incoming.iter();
            incoming
                .filter_map(|update| Some((update.destination.clone(), update.message_id.clone()?)))
                .collect()
        };
        for (destination, message) in left {
            let _ = self.input_delivery(&destination, &message, None);
        }
        self.inbox = Some(inbox);
    }

    fn acknowledge_input(
        &mut self,
        destination: &Destination,
        message_id: &str,
        outcome: InputOutcome,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let outcome = match outcome {
            InputOutcome::Accepted => wire::Outcome::Accepted,
            InputOutcome::Rejected => wire::Outcome::Rejected,
        };
        // First: a restart forgets the message, and its device still asks after it.
        state.send_ended(message_id, outcome);
        let message = state
            .message_mut(&topic, message_id)
            .context("Unknown app input message")?;
        message.outcome = Some(outcome);
        message.reason = None;
        state
            .emit(json!({"type": "outcome", "topic": topic, "id": message_id, "outcome": outcome}));
        if outcome == wire::Outcome::Rejected
            && let Some(topic) = &topic
            && state
                .flights
                .get(topic)
                .is_some_and(|flight| flight.message.as_deref() == Some(message_id))
        {
            // A refused queued message stops the queue until the owner resumes it.
            state.flights.remove(topic);
            state.paused.insert(topic.clone());
            state.emit_queue(topic);
        }
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    fn explain_rejection(
        &mut self,
        destination: &Destination,
        message_id: &str,
        reason: &str,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let message = state
            .message_mut(&topic, message_id)
            .context("Unknown app input message")?;
        ensure!(
            message.outcome == Some(wire::Outcome::Rejected),
            "Only a refused message carries a reason"
        );
        let reason = match message.reason.take() {
            Some(earlier) => format!("{earlier}\n{reason}"),
            None => reason.to_owned(),
        };
        let reason: String = reason.chars().take(MAX_REASON_CHARS).collect();
        message.reason = Some(reason.clone());
        state.emit(json!({"type": "outcome", "topic": topic, "id": message_id,
            "outcome": wire::Outcome::Rejected, "reason": reason}));
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    fn created_cursor(&self, _destination: &Destination) -> Option<HistoryCursor> {
        None
    }

    fn create_group(&mut self, project: &str, name: &str) -> Result<String> {
        self.create_group(project, name)
    }

    fn arrange_group(&mut self, group: &str, name: &str, rename: bool, first: bool) -> Result<()> {
        App::arrange_group(self, group, name, rename, first)
    }

    fn move_chats(&mut self, from: &str, into: &str, threads: Option<&[String]>) -> Result<bool> {
        self.move_chats(from, into, threads)?;
        Ok(true)
    }

    fn opened_for(&mut self, agent: &crate::router::Agent) -> crate::Opened {
        self.hub.lock().opened_for(agent)
    }

    fn create(&mut self, name: &str, group: Option<&str>) -> Result<Destination> {
        self.create(name, group)
    }

    fn create_for(
        &mut self,
        name: &str,
        group: Option<&str>,
        agent: &crate::router::Agent,
    ) -> Result<Destination> {
        self.open_topic(name, group, Some(agent))
    }

    fn rename(&mut self, destination: &Destination, name: &str) -> Result<RenameOutcome> {
        self.rename(destination, name)
    }

    fn confirm_rename(&mut self, destination: &Destination, name: &str) -> Result<bool> {
        self.confirm_rename(destination, name)
    }

    fn delete_topic(&mut self, destination: &Destination) -> Result<()> {
        self.delete_topic(destination)
    }

    fn render(&self, text: &str, format: Format) -> Result<Vec<Rendered>> {
        let markdown = matches!(format, Format::Markdown);
        let format = match format {
            Format::Plain => "plain",
            Format::Markdown => "markdown",
            Format::Question => "question",
        };
        let mut rendered: Vec<Rendered> = chunks(text, MAX_CHUNK_UNITS)
            .into_iter()
            .map(|text| Rendered {
                payload: json!({"text": text, "format": format}),
            })
            .collect();
        // Pages the reply links travel with its last part; only their paths
        // enter the rendered payload, so delivery receipts stay small.
        let linked = if markdown {
            page_links(text, &self.pages, self.web.as_ref(), |page| {
                self.hub.lock().page_elsewhere(page)
            })
        } else {
            Linked::default()
        };
        if let Some(last) = rendered.last_mut() {
            if !linked.files.is_empty() {
                last.payload["pages"] = json!(linked.files);
            }
            if !linked.elsewhere.is_empty() {
                last.payload["pages_elsewhere"] = json!(linked.elsewhere);
            }
        }
        Ok(rendered)
    }

    fn page_link(&self, page: &str) -> Option<String> {
        Some(self.web.as_ref()?.page(page))
    }

    /// The anchor goes on the reply's first part.
    fn render_final(&self, text: &str, anchor: &str) -> Result<Vec<Rendered>> {
        let mut parts = self.render(text, Format::Markdown)?;
        if let Some(first) = parts.first_mut() {
            first.payload["anchor"] = json!(anchor);
        }
        Ok(parts)
    }

    fn set_quiet(&mut self, quiet: bool) {
        self.quiet = quiet;
    }

    fn set_routine(&mut self, routine: bool) {
        self.routine = routine;
    }

    fn set_flagged(&mut self, flagged: bool) {
        self.flagged = flagged;
    }

    fn set_alerting(&mut self, alerting: bool) {
        self.alerting = alerting;
    }

    fn set_note(&mut self, note: bool) {
        self.note = note;
    }

    fn set_chats(&mut self, chats: &[crate::Chat]) {
        self.set_chats(chats)
    }

    fn render_progress(&self, text: &str) -> Result<Rendered> {
        Ok(Rendered {
            payload: json!({"text": crate::utf16_tail(text, PROGRESS_UNITS), "format": "progress"}),
        })
    }

    fn render_progress_edits(
        &self,
        text: &str,
        edits: &[wire::LiveEdit],
        link: Option<&str>,
    ) -> Result<Rendered> {
        Ok(Rendered {
            payload: json!({
                "text": crate::utf16_tail(text, PROGRESS_UNITS),
                "format": "progress",
                "edits": edits,
                "edits_link": link,
            }),
        })
    }

    fn render_styled(&self, text: &StyledText) -> Result<Vec<Rendered>> {
        Ok(vec![Rendered {
            payload: json!({"text": text.text, "bold": text.bold, "format": "styled"}),
        }])
    }

    fn render_progress_card(
        &self,
        progress: &wire::Progress,
        text: &str,
        _markdown: &str,
    ) -> Result<Vec<Rendered>> {
        Ok(vec![Rendered {
            payload: json!({"text": text, "format": "progress_card", "progress": progress}),
        }])
    }

    fn render_progress_update(
        &self,
        update: &wire::ProgressUpdate,
        text: &str,
    ) -> Result<Rendered> {
        Ok(Rendered {
            payload: json!({"text": text, "format": "progress_update", "progress_update": update}),
        })
    }

    fn show_progress(&mut self, destination: &Destination, progress: Option<&wire::Progress>) {
        self.show_progress(destination, progress)
    }

    fn is_newest(&self, destination: &Destination, id: &str) -> Option<bool> {
        let state = self.hub.lock();
        let topic = Self::check(&state, destination).ok()?;
        Some(
            state
                .messages
                .get(&topic)
                .and_then(|messages| messages.back())
                .is_some_and(|newest| newest.id == id),
        )
    }

    fn send(&mut self, destination: &Destination, message: &Rendered) -> Result<()> {
        self.deliver(destination, message).map(|_| ())
    }

    fn send_tracked(&mut self, destination: &Destination, message: &Rendered) -> Result<String> {
        self.deliver(destination, message)
    }

    fn edit(
        &mut self,
        destination: &Destination,
        message_id: &str,
        message: &Rendered,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let body = content(&message.payload)?;
        if state.message_mut(&topic, message_id).is_none() {
            // Messages live in memory, but the router's receipts survive restarts:
            // an edit re-creates the message this hub issued under the same ID.
            let id = state.issued(message_id).context("Unknown app message")?;
            let mut created = wire::Message::new(
                message_id.into(),
                topic.clone(),
                Sender::Agent,
                (id / 1000) as i64,
                Kind::Text,
                String::new(),
            );
            created.quiet = state.quiet_in(topic.as_deref(), self.quiet || self.note);
            state.push_quiet(created);
        }
        let current = state
            .message_mut(&topic, message_id)
            .context("Unknown app message")?;
        ensure!(
            current.from == Sender::Agent,
            "Only agent messages can be edited"
        );
        let before = current.clone();
        body.apply(current);
        current.edited = Some(crate::app_devices::now_ms());
        // A question whose buttons an edit takes away was answered: its notice is
        // stale. An approval still open only moved to the agent's terminal.
        let answered = !before.buttons.is_empty()
            && current.buttons.is_empty()
            && !current
                .approval
                .as_ref()
                .is_some_and(|approval| approval.decision.is_none());
        state.emit_change(&topic, message_id, Some(before));
        if answered {
            state.clear_notices(vec![crate::apns::Cleared {
                topic: topic.clone(),
                upto: None,
                message: Some(message_id.to_owned()),
            }]);
        }
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    fn clear_keyboard(&mut self, destination: &Destination, message_id: &str) -> Result<()> {
        self.cleared(destination, message_id, None)
    }

    fn clear_unanswerable(
        &mut self,
        destination: &Destination,
        message_id: &str,
        answerable: wire::Answerable,
    ) -> Result<()> {
        self.cleared(destination, message_id, Some(answerable))
    }

    /// The card stays, saying how the dialog ended, without its buttons.
    fn settle_approval(
        &mut self,
        destination: &Destination,
        message_id: &str,
        decision: wire::ApprovalDecision,
        answerable: Option<wire::Answerable>,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let Some(current) = state.message_mut(&topic, message_id) else {
            drop(state);
            return self.cleared(destination, message_id, answerable);
        };
        let before = current.clone();
        current.buttons.clear();
        if let Some(approval) = current.approval.as_mut() {
            approval.decision = Some(decision);
            if answerable.is_some() {
                approval.answerable = answerable;
            }
        }
        if *current != before {
            state.emit_change(&topic, message_id, Some(before));
            state.clear_notices(vec![crate::apns::Cleared {
                topic: topic.clone(),
                upto: None,
                message: Some(message_id.to_owned()),
            }]);
            drop(state);
            self.hub.changed.notify_all();
        }
        Ok(())
    }

    fn download(&mut self, photo: &RemotePhoto) -> Result<vendetta_media::Image> {
        let bytes = self.blob(&photo.id)?;
        vendetta_media::Image::from_bytes(bytes.to_vec())
    }

    fn download_document(&mut self, document: &RemoteDocument) -> Result<Vec<u8>> {
        let bytes = self.blob(&document.id)?;
        ensure!(
            bytes.len() <= vendetta_media::MAX_DOCUMENT_BYTES,
            "Document exceeds 20 MiB"
        );
        Ok(bytes.to_vec())
    }

    fn kept_file(&mut self, document: &RemoteDocument) -> Result<std::path::PathBuf> {
        self.hub
            .media()
            .path(&document.id)
            .context("The file is no longer kept")
    }

    fn download_voice(&mut self, voice: &RemoteVoice) -> Result<vendetta_transcription::Audio> {
        let bytes = self.blob(&voice.id)?;
        vendetta_transcription::Audio::from_bytes(bytes.to_vec())
    }

    fn keep_recordings(&mut self, message_id: &str, voices: &[String]) {
        if let Err(error) = self.hub.media().await_words(message_id, voices) {
            eprintln!("app: a recording was not marked as needed: {error:#}");
        }
    }

    fn let_go_recordings(&mut self, message_id: &str) {
        if let Err(error) = self.hub.media().have_words(message_id) {
            eprintln!("app: a recording was not let go: {error:#}");
        }
    }

    fn kept_recordings(&mut self) -> Vec<String> {
        self.hub.media().awaiting_words()
    }

    fn send_image(
        &mut self,
        destination: &Destination,
        image: &vendetta_media::Image,
        caption: Option<&str>,
    ) -> Result<()> {
        self.send_image(destination, image, caption)
    }

    fn new_tick(&mut self) {
        self.backfilled = Backfilled::default();
        self.quiet = false;
        self.routine = false;
        self.flagged = false;
        self.copy_linked();
    }

    fn max_file_bytes(&self) -> Option<u64> {
        Some(vendetta_media::file::MAX_FILE_BYTES)
    }

    fn media_decision(
        &mut self,
        destination: &Destination,
        anchor: &str,
        path: &Path,
    ) -> Option<std::result::Result<wire::BlobRef, vendetta_media::video::Refusal>> {
        self.media_decision(destination, anchor, path)
    }

    fn pin_media(
        &mut self,
        destination: &Destination,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &Path,
    ) -> std::result::Result<wire::BlobRef, vendetta_media::video::Refusal> {
        self.pin_media(destination, anchor, kind, path)
    }

    fn pin_staged_media(
        &mut self,
        destination: &Destination,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &Path,
        source: crate::StagedTemp,
    ) -> std::result::Result<wire::BlobRef, vendetta_media::video::Refusal> {
        self.pin_staged_media(destination, anchor, kind, path, source)
    }

    fn record_media_refusal(
        &mut self,
        destination: &Destination,
        anchor: &str,
        path: &Path,
        refusal: vendetta_media::video::Refusal,
    ) {
        self.record_media_refusal(destination, anchor, path, refusal);
    }

    fn attach_tracks(
        &mut self,
        destination: &Destination,
        anchor: &str,
        videos: &[(PathBuf, Option<usize>)],
        attached: &mut [crate::Attached],
        subtitles: &[(PathBuf, String)],
    ) -> Vec<String> {
        self.attach_tracks(destination, anchor, videos, attached, subtitles)
    }

    fn attach_staged_tracks(
        &mut self,
        destination: &Destination,
        anchor: &str,
        videos: &[(PathBuf, Option<usize>)],
        attached: &mut [crate::Attached],
        subtitles: &[(PathBuf, String, Option<crate::StagedTemp>)],
    ) -> Vec<String> {
        self.attach_staged_tracks(destination, anchor, videos, attached, subtitles)
    }

    fn track_decided(
        &self,
        destination: &Destination,
        anchor: &str,
        videos: &[(PathBuf, Option<usize>)],
        path: &Path,
    ) -> bool {
        self.track_decided(destination, anchor, videos, path)
    }

    fn send_media(
        &mut self,
        destination: &Destination,
        anchor: &str,
        media: &crate::Attached,
    ) -> Result<()> {
        self.send_media(destination, anchor, media)
    }

    fn answer_callback(&mut self, id: &str, text: &str) -> Result<()> {
        self.toast(id, text, false)
    }

    fn answer_callback_refusal(&mut self, id: &str, text: &str) -> Result<()> {
        self.toast(id, text, true)
    }

    fn progress_pages(&self) -> Option<usize> {
        Some(PROGRESS_UNITS)
    }

    fn show_spoken(
        &mut self,
        destination: &Destination,
        message_id: &str,
        transcripts: &[(Option<u32>, String)],
        key: &str,
    ) -> Result<bool> {
        self.show_spoken(destination, message_id, transcripts, key)
    }

    fn offer_transcription(&mut self, available: bool) {
        self.hub.transcription.store(available, Ordering::Relaxed);
    }

    fn show_transcription(
        &mut self,
        destination: &Destination,
        message_id: &str,
        text: &str,
    ) -> Result<bool> {
        self.show_transcription(destination, message_id, text)
    }

    fn input_delivery(
        &mut self,
        destination: &Destination,
        message_id: &str,
        delivery: Option<wire::Receipt>,
    ) -> Result<bool> {
        self.input_delivery(destination, message_id, delivery)
    }

    fn input_row(
        &mut self,
        destination: &Destination,
        message_id: &str,
        row: Option<&GivenRow>,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        state.input_row(&topic, message_id, row);
        self.hub.note_sent(&state, &topic, message_id);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    fn input_cancellable(&mut self, destination: &Destination, message_id: &str) -> Result<bool> {
        self.input_cancellable(destination, message_id)
    }

    fn input_waits(
        &mut self,
        destination: &Destination,
        message_id: &str,
        why: &str,
    ) -> Result<bool> {
        self.input_waits(destination, message_id, why)
    }

    fn show_history(
        &mut self,
        destination: &Destination,
        entries: &[crate::HistoryEntry],
    ) -> Result<()> {
        self.show_entries(destination, entries, true)
    }

    fn show_prompts(
        &mut self,
        destination: &Destination,
        before: &[crate::HistoryEntry],
        entries: &[crate::HistoryEntry],
        goes_on: bool,
    ) -> Result<bool> {
        let joined = match entries.first() {
            Some(oldest) => {
                let topic = Self::topic_key(destination)?;
                let shown = self.hub.lock().shown_ids(&topic);
                let id = |entry: &crate::HistoryEntry| history::history_id(entry.ts_ms, entry.key);
                let mut until = before.iter().chain([oldest]);
                until.any(|entry| shown.contains(&id(entry).to_string()))
            }
            None => true,
        };
        if goes_on && !joined {
            // Said first: an app doesn't take these for all there is up to them.
            self.history_lacking(destination);
        }
        self.show_entries(destination, entries, false)?;
        Ok(joined)
    }

    fn set_record(&mut self, record: Option<vendetta_protocol::relayed::Record>) {
        self.record = record;
    }

    fn show_tools(&mut self, destination: &Destination, tools: &[wire::ToolCall]) {
        self.show_tools(destination, tools)
    }

    fn history_failed(&mut self, destination: &Destination, failed: bool) {
        self.with_histories(destination, |state, topic| {
            state.set_history_failed(topic, failed)
        });
    }

    fn history_missing(&mut self, destination: &Destination) {
        self.with_histories(destination, State::set_history_missing);
    }

    fn chats_named(
        &mut self,
        bound: &[crate::router::names::Bound],
        joined: Vec<crate::router::names::Joined>,
    ) -> Result<()> {
        self.hub.lock().chats_named(bound, joined)?;
        self.hub.changed.notify_all();
        Ok(())
    }

    fn agents_listed(&mut self, agents: &[crate::router::Agent]) {
        let now = std::time::Instant::now();
        let mut state = self.hub.lock();
        state.agents_listed(agents, now);
        let differing = state.daily_check(agents, now);
        drop(state);
        self.hub.changed.notify_all();
        if let Some(differing) = differing {
            eprintln!("app: {differing}");
        }
    }

    fn history_read(&mut self, destination: &Destination) {
        self.with_histories(destination, State::set_history_read);
    }

    fn history_goes_on(&mut self, destination: &Destination, goes_on: bool) {
        self.with_histories(destination, |state, topic| {
            state.set_history_goes_on(topic, goes_on);
            false
        });
    }

    fn take_history_retries(&mut self) -> Vec<Destination> {
        self.hub.lock().take_history_retries()
    }

    fn history_reading(&mut self, destination: &Destination) {
        self.with_histories(destination, State::set_history_reading);
    }

    fn history_lacking(&mut self, destination: &Destination) {
        self.with_histories(destination, State::set_history_lacking);
    }

    fn holds_history(&self, destination: &Destination) -> Option<i64> {
        self.hub.lock().history_held(destination.thread.as_deref()?)
    }

    fn history_whole(&mut self, destination: &Destination, ms: i64) {
        self.with_histories(destination, |state, topic| {
            state.set_history_whole(topic, ms);
            false
        });
    }

    fn history_since(&self, destination: &Destination) -> Option<i64> {
        self.hub
            .lock()
            .history_since(destination.thread.as_deref()?)
    }

    fn histories_waiting(&mut self, waiting: &HashSet<Destination>) {
        let waiting = waiting.iter().filter_map(|chat| chat.thread.as_deref());
        self.hub.lock().set_histories_waiting(&waiting.collect());
        self.hub.changed.notify_all();
    }

    fn opened_histories(&mut self) -> Vec<Destination> {
        self.hub.lock().opened_histories()
    }

    fn owner_not_done(&self, destination: &Destination) -> bool {
        self.hub.lock().owner_not_done(destination)
    }

    fn unread_histories(&self) -> (Vec<Destination>, usize) {
        let now = crate::app_devices::now_ms();
        self.hub.lock().unread_histories(now)
    }

    fn wanted_pages(&mut self) -> Vec<crate::HistoryPage> {
        self.hub.lock().wanted_pages()
    }

    fn show_page(
        &mut self,
        page: &crate::HistoryPage,
        entries: &[crate::HistoryEntry],
        goes_on: bool,
    ) -> Result<()> {
        self.show_page(page, entries, goes_on)
    }

    fn show_subagents(&mut self, destination: &Destination, subagents: &[wire::Subagent]) {
        self.show_subagents(destination, subagents)
    }

    fn request_reply(&mut self, destination: &Destination, text: &str) -> Result<String> {
        ensure!(!text.is_empty(), "Empty reply prompt");
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let id = state.next_id().to_string();
        let mut message = wire::Message::new(
            id.clone(),
            topic,
            Sender::Agent,
            crate::app_devices::now_ms(),
            Kind::Text,
            text.into(),
        );
        message.reply_prompt = true;
        message.quiet = state.quiet_in(message.topic.as_deref(), self.quiet || self.note);
        notify(&mut state, &message);
        state.push_message(message);
        drop(state);
        self.hub.changed.notify_all();
        Ok(id)
    }

    fn timer_started(
        &mut self,
        destination: Option<&Destination>,
        id: u64,
        text: &str,
        ends_ms: i64,
        _sound: wire::AlertSound,
        origin: Option<&wire::Origin>,
    ) -> Result<()> {
        self.timer_started(destination, id, text, ends_ms, _sound, origin)
    }

    fn alert(
        &mut self,
        destination: Option<&Destination>,
        id: u64,
        text: &str,
        sound: wire::AlertSound,
        origin: Option<&wire::Origin>,
    ) -> Result<()> {
        self.alert(destination, id, text, sound, origin)
    }

    fn show_person_note(
        &mut self,
        destination: &Destination,
        note: &crate::PersonNote,
        live: bool,
    ) -> Result<()> {
        self.show_person_note(destination, note, live)
    }

    fn timer_cancelled(&mut self, _destination: Option<&Destination>, id: u64) -> Result<()> {
        self.timer_cancelled(_destination, id)
    }
}

mod alerts;
mod chats;
mod history;
pub(super) use history::entry_message;
