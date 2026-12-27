//! A running turn's progress and its replies: the running message, its pages, and draining the transcript into the chat.

use super::*;

impl Router {
    pub(super) fn sync_running(&mut self, index: usize, agent: &Agent, due: bool) -> Result<()> {
        if !self.has(agent.provider.as_str(), Capability::Transcripts)
            || agent.session_id.is_empty()
        {
            return Ok(());
        }
        let key = &agent.conversation_key;
        let mut live = self.live_text.remove(key).unwrap_or_default();
        if live.process_key != agent.process_key {
            live = LiveText {
                process_key: agent.process_key.clone(),
                ..LiveText::default()
            };
        }
        let result = self.update_running(index, agent, &mut live, due);
        self.live_text.insert(key.clone(), live);
        result
    }

    /// Publishes progress an edit's pacing held back, before a final reply
    /// ends the turn: the next read may start another turn and drop it.
    fn flush_running(&mut self, index: usize, agent: &Agent) {
        let key = agent.conversation_key.clone();
        let Some(mut live) = self.live_text.remove(&key) else {
            return;
        };
        // A change that settled while paced out shows too: its text is already shown.
        if live.process_key == agent.process_key
            && (live.text.len() > live.shown || !live.edits.is_empty())
        {
            live.next_edit = None;
            // Progress is optional; a failed edit waits out its backoff as any does.
            let _ = self.update_running(index, agent, &mut live, false);
        }
        self.live_text.insert(key, live);
    }

    /// A turn that outgrows its progress message continues in a new one below,
    /// starting with what the full one never showed; the full one keeps every
    /// response it showed. An uncertain receipt stays as it is.
    pub(super) fn turn_page(&mut self, index: usize, live: &mut LiveText) -> Result<()> {
        let Some(units) = self.transport.progress_pages() else {
            return Ok(());
        };
        if live.shown == 0
            || live.text.encode_utf16().count() <= units
            || self.state.topics[index]
                .running
                .as_ref()
                .is_none_or(|running| running.uncertain)
        {
            return Ok(());
        }
        let full = self.state.topics[index].running.take();
        if let Err(error) = self.save() {
            self.state.topics[index].running = full;
            return Err(error);
        }
        let rest = live.text[live.shown..].trim_start_matches('\n');
        let marks = vendetta_protocol::marks_at(&live.text, live.text.len() - rest.len());
        live.text = format!("{marks}{rest}");
        live.shown = 0;
        live.sent = None;
        live.next_edit = None;
        Ok(())
    }

    /// `due` reads new progress; otherwise only pending edits publish.
    pub(super) fn update_running(
        &mut self,
        index: usize,
        agent: &Agent,
        live: &mut LiveText,
        due: bool,
    ) -> Result<()> {
        if !self.progress_content.commentary && !self.progress_content.reasoning {
            return Ok(());
        }
        if live.cursor.is_none()
            && agent.state == AgentState::Running
            && matches!(
                self.state.topics[index].state,
                Some(AgentState::Idle | AgentState::Input)
            )
        {
            live.fresh_start = true;
        }
        let personal = self.state.topics[index]
            .destination
            .as_ref()
            .is_some_and(|destination| self.personal_destination(destination));
        let mut args = json!({"id": agent.id, "content": self.progress_content});
        if let Some(cursor) = &live.cursor {
            args["cursor"] = json!(cursor);
        } else if live.fresh_start {
            args["from_turn_start"] = json!(true);
        }
        let awaiting_turn = live.turn_id.is_none();
        // Progress is optional. An unreadable live source must not block final
        // replies; it is retried on the next tick instead of waiting for an event.
        let batch = if due {
            let batch = self
                .call("read_agent_progress", args)
                .ok()
                .and_then(|value| serde_json::from_value::<Commentary>(value).ok())
                .map(|mut batch| {
                    // A change outside the bounds is dropped; the rest of the batch stands.
                    batch.edits.retain(shown_edit);
                    batch.edits.truncate(96);
                    batch
                })
                .filter(|batch| {
                    batch.id == agent.id
                        && batch.cursor.len() <= 16 * 1024
                        && batch.text.len() <= 64 * 1024
                        && batch.turn_id.as_deref().is_none_or(|id| bounded(id, 256))
                        && batch.tools.len() <= 4
                        && batch.tools.iter().all(shown_tool)
                        && batch.subagents.len() <= 16
                        && batch.subagents.iter().all(|subagent| {
                            bounded(&subagent.id, 128)
                                && bounded(&subagent.description, 1024)
                                && subagent
                                    .activity
                                    .as_deref()
                                    .is_none_or(|text| bounded(text, 1024))
                                && [&subagent.kind, &subagent.name, &subagent.model]
                                    .iter()
                                    .all(|text| {
                                        text.as_deref().is_none_or(|text| bounded(text, 256))
                                    })
                                && subagent.tools.len() <= 4
                                && subagent.tools.iter().all(shown_tool)
                        })
                });
            if batch.is_none() {
                self.read_failed(&agent.process_key);
            }
            batch.filter(|batch| batch.supported).map(|mut batch| {
                // They stand in the text from here on, as the other marks do.
                vendetta_protocol::put_pieces(&mut batch.text, &batch.pieces);
                batch
            })
        } else {
            None
        };
        if let Some(batch) = batch {
            // Outside a turn only subagents' calls are in flight. Live views,
            // redrawn each tick from the worker: no commit before them.
            if let Some(destination) = &self.state.topics[index].destination {
                self.transport
                    .unrecorded()
                    .show_tools(destination, &batch.tools);
                self.transport
                    .unrecorded()
                    .show_subagents(destination, &batch.subagents);
            }
            if batch.reset || live.turn_id != batch.turn_id {
                live.text.clear();
                live.edits.clear();
                live.shown = 0;
                live.sent = None;
                live.next_edit = None;
                live.schedule_run = None;
            }
            for edit in batch.edits {
                merge_edit(&mut live.edits, edit);
            }
            if batch.turn_id.is_some()
                && live.turn_id != batch.turn_id
                && let Some(destination) = self.state.topics[index].destination.clone()
            {
                self.show_prompts(&destination, agent);
            }
            live.cursor = Some(batch.cursor);
            live.fresh_start = false;
            let master = self.state.topics[index]
                .destination
                .as_ref()
                .is_some_and(|destination| self.master_destination(destination));
            live.schedule_run = if master { batch.schedule_run } else { None };
            live.turn_id = batch.turn_id;
            if !batch.text.is_empty() && live.turn_id.is_some() {
                live.text.push_str(if live.text.is_empty() {
                    batch.text.trim_start_matches('\n')
                } else {
                    &batch.text
                });
                self.turn_page(index, live)?;
                // Enough UTF-8 bytes for any 4000-unit Telegram tail, without retaining a turn.
                let before = live.text.len();
                vendetta_protocol::trim_progress(&mut live.text);
                if live.text.len() != before {
                    live.shown = 0;
                }
            }
        }
        // A failed send or edit waits out its backoff; final delivery never does.
        if live.retry_at.is_some_and(|at| Instant::now() < at) {
            return Ok(());
        }
        if let Some(running) = &self.state.topics[index].running
            && running.uncertain
        {
            // Once its turn is over, nothing more will be written to an uncertain
            // message, so its receipt retires and the next turn starts a new one.
            // Questions and approvals pause a turn; only an idle agent has finished it.
            let finished = match agent.state {
                AgentState::Idle => true,
                AgentState::Input => !agent.question_pending,
                _ => false,
            };
            let over = finished
                || running.process_key != agent.process_key
                || live
                    .turn_id
                    .as_ref()
                    .is_some_and(|turn| running.turn_id.as_ref() != Some(turn));
            // A send without a receipt may have shown a message no edit can reach:
            // progress continues in a new one. An uncertain edit of a known receipt
            // is overwritten by the next edit, which only replaces what it shows.
            if over || running.message_id.is_none() {
                self.state.topics[index].running = None;
                self.save()?;
            }
        }
        let topic = &self.state.topics[index];
        let observed_start =
            agent.state == AgentState::Running && topic.state != Some(AgentState::Running);
        let same_turn = topic.running.as_ref().is_some_and(|running| {
            running.process_key == agent.process_key
                && ((running.turn_id.is_some() && running.turn_id == live.turn_id)
                    || (running.turn_id.is_none() && awaiting_turn && !observed_start))
        });
        // Only new commentary may publish. Task text never enters the durable receipt.
        let changed = !live.text.is_empty();
        if personal
            && (!changed
                || (same_turn
                    && agent.state == AgentState::Running
                    && live.next_edit.is_some_and(|at| Instant::now() < at)))
        {
            return Ok(());
        }
        let footer = (personal && !self.transport.capabilities().shows_tasks)
            .then(|| self.personal_footer());
        let tail = crate::utf16_tail(&live.text, self.transport.progress_pages().unwrap_or(4000));
        let commentary = if footer.is_none() {
            tail.as_ref()
        } else {
            live.text.as_str()
        };
        let start = !same_turn && changed && (!commentary.is_empty() || footer.is_some());
        if !start {
            let Some(running) = &topic.running else {
                return Ok(());
            };
            if running.process_key != agent.process_key
                || !changed
                || (commentary.is_empty() && footer.is_none())
                || running
                    .turn_id
                    .as_ref()
                    .is_some_and(|id| Some(id) != live.turn_id.as_ref())
                || (agent.state == AgentState::Running
                    && live.next_edit.is_some_and(|at| Instant::now() < at))
            {
                return Ok(());
            }
            ensure!(
                running.message_id.is_some(),
                "Missing running-message receipt"
            );
        }
        let destination = topic
            .destination
            .clone()
            .context("Unbound progress topic")?;
        ensure!(
            !self.notice_pending(&destination),
            "Progress destination has an uncertain notice"
        );
        if let Some(key) = &live.schedule_run
            && !self.reminder_eligible(key, agent)?
        {
            return Ok(());
        }
        let commentary = if personal {
            strip_reminder_marker(commentary, live.schedule_run.as_deref())
        } else {
            commentary
        };
        let commentary = self.outbound_references(commentary);
        let commentary = commentary.as_ref();
        let rendered = match &footer {
            Some(footer) => self.transport.render_progress_footer(commentary, footer)?,
            None if live.edits.is_empty() => vec![self.transport.render_progress(commentary)?],
            None => {
                // The changes the text still names: it keeps its newest part only.
                let named: Vec<_> = live
                    .edits
                    .iter()
                    .filter(|edit| commentary.contains(&edit_mark(&edit.key)))
                    .cloned()
                    .collect();
                let link = work_link(agent);
                vec![
                    self.transport
                        .render_progress_edits(commentary, &named, link.as_deref())?,
                ]
            }
        };
        ensure!(!rendered.is_empty(), "Invalid running-message page count");
        let checksum = fingerprint(&rendered, &[])?;
        if !start && live.sent.as_deref() == Some(&checksum) {
            return Ok(());
        }
        let existing_pages = if start {
            0
        } else {
            1 + topic.running.as_ref().unwrap().additional_message_ids.len()
        };
        // Telegram cannot delete progress pages. Resolve surplus slots in place,
        // retaining their receipts so subsequent growth edits instead of resending.
        let resolved = if rendered.len() < existing_pages {
            Some(self.transport.render_progress("No additional tasks.")?)
        } else {
            None
        };
        // The worker read the exact process the handle names and checked it
        // again after; the current listing confirms the binding without
        // another scan.
        let agents = self.discover_observed()?;
        let fresh = self.target_in(&agents, &agent.conversation_key, false)?;
        ensure!(
            fresh.id == agent.id
                && fresh.process_key == agent.process_key
                && fresh.session_id == agent.session_id,
            "Progress target changed"
        );
        if start {
            self.state.topics[index].running = Some(RunningMessage {
                process_key: agent.process_key.clone(),
                turn_id: live.turn_id.clone(),
                message_id: None,
                additional_message_ids: Vec::new(),
                uncertain: true,
            });
        }
        for page in 0..rendered.len().max(existing_pages) {
            if let Some(key) = &live.schedule_run
                && !self.reminder_eligible(key, agent)?
            {
                return Ok(());
            }
            let rendered = rendered.get(page).or(resolved.as_ref()).unwrap();
            let running = self.state.topics[index].running.as_mut().unwrap();
            running.turn_id = live.turn_id.clone();
            let was_uncertain = running.uncertain;
            running.uncertain = true;
            self.save()?;
            self.active()?;
            self.commit()?;
            let running = self.state.topics[index].running.as_ref().unwrap();
            let message_id = if page == 0 {
                running.message_id.as_ref()
            } else {
                running.additional_message_ids.get(page - 1)
            };
            if let Some(id) = message_id {
                if let Err(error) = self.transport.unrecorded().edit(&destination, id, rendered) {
                    return self.progress_failed(index, live, was_uncertain, error);
                }
            } else {
                // A turn's progress notifies no one, quiet or not: only its reply,
                // a question, an approval, or an alert does.
                self.transport.unrecorded().set_quiet(true);
                let sent = self
                    .delivery()
                    .map(|delivery| delivery.send_tracked(&destination, rendered));
                self.transport.unrecorded().set_quiet(false);
                let id = match sent? {
                    Ok(id) => id,
                    Err(error) => return self.progress_failed(index, live, was_uncertain, error),
                };
                let running = self.state.topics[index].running.as_mut().unwrap();
                ensure!(
                    bounded(&id, 256)
                        && running.message_id.as_ref() != Some(&id)
                        && !running.additional_message_ids.contains(&id),
                    "Invalid running-message receipt"
                );
                if page == 0 {
                    running.message_id = Some(id);
                } else {
                    running.additional_message_ids.push(id);
                }
            }
            self.state.topics[index].running.as_mut().unwrap().uncertain = false;
            if let Err(error) = self.save() {
                self.state.topics[index].running.as_mut().unwrap().uncertain = true;
                return Err(error);
            }
        }
        live.sent = Some(checksum);
        live.shown = live.text.len();
        live.next_edit = Some(Instant::now() + crate::timer("PROGRESS_EDIT", PROGRESS_EDIT));
        live.retry_at = None;
        if live.failures > 0 {
            live.failures = 0;
            eprintln!("{} progress delivery recovered", self.transport.platform());
        }
        Ok(())
    }

    /// A progress send or edit that failed settles what it can and retries later.
    /// A refusal delivered nothing; a message gone or too long for its edit starts
    /// a new one; anything else stays uncertain until a later edit overwrites it or
    /// its turn ends. Progress is display only: one topic's failure never fails the
    /// tick, and owner input is never involved.
    fn progress_failed(
        &mut self,
        index: usize,
        live: &mut LiveText,
        was_uncertain: bool,
        error: anyhow::Error,
    ) -> Result<()> {
        let (refused, gone) = progress_failure(&error);
        let topic = &mut self.state.topics[index];
        let running = topic.running.as_mut().unwrap();
        if gone || (refused.is_some() && running.message_id.is_none()) {
            topic.running = None;
        } else if refused.is_some() {
            running.uncertain = was_uncertain;
        }
        self.save()?;
        live.failures = live.failures.saturating_add(1);
        let backoff = PROGRESS_RETRY
            .saturating_mul(1 << live.failures.saturating_sub(1).min(8))
            .min(PROGRESS_RETRY_MAX);
        let delay = refused
            .flatten()
            .map_or(backoff, |after| after.max(backoff));
        live.retry_at = Some(after(delay));
        // Unsent text stays unshown, so the retry carries it.
        live.sent = None;
        if live.failures == 1 {
            eprintln!(
                "{} progress delivery failed ({}); retrying with backoff",
                self.transport.platform(),
                crate::diagnostic(&error)
            );
        }
        Ok(())
    }

    /// After an accepted prompt, later progress starts a new message below it. The
    /// old message keeps what it showed; an uncertain receipt stays as it is.
    pub(super) fn start_progress_below(&mut self, update: &Incoming) {
        let prompt = update
            .text
            .as_deref()
            .is_none_or(|text| !text.trim_start().starts_with('/'));
        if !prompt || !self.transport.capabilities().progress_follows_input {
            return;
        }
        let Some(topic) = self
            .state
            .topics
            .iter_mut()
            .find(|topic| topic.destination.as_ref() == Some(&update.destination))
        else {
            return;
        };
        if topic
            .running
            .as_ref()
            .is_some_and(|running| !running.uncertain)
        {
            topic.running = None;
            if let Some(live) = self.live_text.get_mut(&topic.conversation_key) {
                live.text.clear();
                live.shown = 0;
                live.sent = None;
                live.next_edit = None;
            }
        }
    }

    /// Returns true only when every available final reply page has been drained.
    pub(crate) fn drain(&mut self, index: usize, agent: &Agent) -> Result<bool> {
        Ok(self.drain_replies(index, agent)? != Drained::Partly)
    }

    /// Sends the final replies past the topic's cursor, a few pages at a time.
    pub(super) fn drain_replies(&mut self, index: usize, agent: &Agent) -> Result<Drained> {
        if !self.has(agent.provider.as_str(), Capability::Transcripts) {
            if self.state.topics[index].supported != Some(false) {
                self.state.topics[index].supported = Some(false);
                self.save()?;
            }
            return Ok(Drained::All);
        }
        if agent.session_id.is_empty() {
            return Ok(Drained::All);
        }
        let key = &self.state.topics[index].conversation_key;
        if let Some(until) = self.reply_retry.get(key) {
            if Instant::now() < *until {
                return Ok(Drained::Partly);
            }
            self.reply_retry.remove(key);
        }
        let mut sent = 0;
        for _ in 0..PAGES_PER_TICK {
            self.active()?;
            ensure!(
                self.state.topics[index].pending.is_none(),
                "Agent topic has an uncertain operation"
            );
            let before_cursor = self.state.topics[index].cursor.clone();
            let baseline = before_cursor.is_none();
            let mut args = json!({"id": agent.id});
            // Its reply's images are loaded where it runs when this router's
            // disk is not its worker's.
            if agent.sandbox.is_none() && self.files_unreachable(agent) {
                args["load_images"] = json!(true);
            }
            if let Some(cursor) = &self.state.topics[index].cursor {
                args["cursor"] = json!(cursor);
            }
            // A failed read keeps its conversation troubled until a read really succeeds,
            // whatever the ticks between that do not read it.
            let key = self.state.topics[index].conversation_key.clone();
            let value = match self.call("read_agent_messages", args) {
                Ok(value) => {
                    self.unread.remove(&key);
                    value
                }
                Err(error) => {
                    self.unread.insert(key);
                    return Err(error);
                }
            };
            let mut batch: Batch = serde_json::from_value(value)
                .map_err(|_| anyhow::anyhow!("Invalid agent final reply batch"))?;
            for message in &mut batch.messages {
                cut_reply(&mut message.text);
            }
            let mut ids = HashSet::new();
            ensure!(
                batch.id == agent.id
                    && batch.untrusted
                    && batch.cursor.len() <= 8192
                    && batch.messages.len() <= 64
                    && batch
                        .messages
                        .iter()
                        .all(|message| bounded(&message.id, 256) && ids.insert(&message.id)),
                "Invalid agent final reply batch"
            );
            let support_changed = self.state.topics[index].supported != Some(batch.supported);
            self.state.topics[index].supported = Some(batch.supported);
            let cursor_changed =
                self.state.topics[index].cursor.as_deref() != Some(batch.cursor.as_str());
            if baseline || !batch.supported {
                ensure!(
                    self.state.topics[index].progress.is_empty(),
                    "Reply support changed during partial delivery"
                );
                if cursor_changed || support_changed {
                    self.state.topics[index].cursor = Some(batch.cursor);
                    self.save()?;
                }
                return Ok(Drained::All); // Never replay messages returned while establishing a baseline.
            }
            // Completed/expired replies no longer depend on their source record.
            // Keep them through this page to suppress replay if they reappear;
            // incomplete deliveries still require the unchanged original batch.
            ensure!(
                self.state.topics[index].progress.iter().all(|progress| {
                    progress.chunks == progress.total_chunks
                        || (!batch.reset
                            && batch
                                .messages
                                .iter()
                                .any(|message| message.id == progress.message_id))
                }),
                "Transcript changed during partial delivery; saved progress was preserved"
            );
            let destination = self.state.topics[index]
                .destination
                .clone()
                .context("Agent topic is unbound")?;
            // A turn too short to be seen running still shows what started it.
            if !batch.messages.is_empty() {
                self.show_prompts(&destination, agent);
                self.flush_running(index, agent);
            }
            for message in &batch.messages {
                let master = self.master_destination(&destination);
                // Consumed replies include timed-out uncertain deliveries. Never
                // rebuild or resend them, even if rendering has since changed.
                if self.state.topics[index].progress.iter().any(|progress| {
                    progress.message_id == message.id && progress.chunks == progress.total_chunks
                }) {
                    continue;
                }
                let reminder = if master {
                    message.schedule_run.as_deref()
                } else {
                    None
                };
                if let Some(key) = reminder
                    && !self.reminder_eligible(key, agent)?
                {
                    self.reminder_receipt(key, "suppressed", agent)?;
                    if let Some(progress) = self.state.topics[index]
                        .progress
                        .iter_mut()
                        .find(|progress| progress.message_id == message.id)
                    {
                        progress.chunks = progress.total_chunks;
                    } else {
                        self.state.topics[index].progress.push(Progress {
                            message_id: message.id.clone(),
                            chunks: 0,
                            total_chunks: 0,
                            fingerprint: "suppressed-personal-reminder".into(),
                            listed: 0,
                            footer: String::new(),
                        });
                    }
                    self.save()?;
                    continue;
                }
                // References name the reply by the exact text the core read.
                let anchor = vendetta_protocol::reference::reply_anchor(&message.text);
                let key = (agent.conversation_key.clone(), message.id.clone());
                if !self.outbound_finals.contains_key(&key) {
                    let text = self
                        .change_links(strip_reminder_marker(&message.text, reminder))
                        .into_owned();
                    let text = self.outbound_references(&text).into_owned();
                    let text = self.reply_pages(agent, &text);
                    self.outbound_finals.insert(key.clone(), text);
                }
                let mut parts = self
                    .transport
                    .render_final(&self.outbound_finals[&key], &anchor)?;
                let text_parts = parts.len();
                let mut footer = Vec::new();
                if self.lists_tasks(&destination) {
                    let key = (agent.conversation_key.clone(), message.id.clone());
                    if !self.personal_finals.contains_key(&key) {
                        let footer = self.personal_footer();
                        self.personal_finals.insert(key.clone(), footer);
                    }
                    footer = self.transport.render_styled(&self.personal_finals[&key])?;
                }
                let remote = self.files_unreachable(agent);
                let images = match reply_images(message, agent, remote, batch.local_root.as_deref())
                {
                    Ok(images) => images,
                    Err(_) => {
                        parts.extend(self.transport.render("Image attachments could not be safely loaded. This reply's text is preserved; no images from it were sent. Use /photo with an exact local image path to request a file explicitly.", Format::Plain)?);
                        Vec::new()
                    }
                };
                let videos = self.reply_media(
                    &destination,
                    agent,
                    &message.text,
                    crate::router::reply_media::ReplyContext {
                        anchor: &anchor,
                        message_id: &message.id,
                        cursor: before_cursor.as_deref(),
                    },
                    &mut parts,
                )?;
                let rendering = Rendering::new(&parts, &footer, text_parts, &images, &videos)?;
                parts.splice(text_parts..text_parts, footer);
                ensure!(
                    rendering.total <= 65536
                        && (!parts.is_empty() || message.text.trim().is_empty()),
                    "Invalid rendered reply"
                );
                let progress_index = if let Some(progress_index) = self.state.topics[index]
                    .progress
                    .iter()
                    .position(|progress| progress.message_id == message.id)
                {
                    progress_index
                } else {
                    self.state.topics[index].progress.push(Progress {
                        message_id: message.id.clone(),
                        chunks: 0,
                        total_chunks: rendering.total,
                        fingerprint: String::new(),
                        listed: 0,
                        footer: String::new(),
                    });
                    self.state.topics[index].progress.len() - 1
                };
                let progress = &mut self.state.topics[index].progress[progress_index];
                let from = rendering.resume_at(progress);
                // Of a reply given up, one line saying so is what is left to send.
                let given_up = match from {
                    Some(from) => {
                        rendering.record(progress, from);
                        None
                    }
                    None => {
                        progress.total_chunks = progress.chunks + 1;
                        eprintln!(
                            "{} reply changed after a part of it was sent; the rest is not sent",
                            self.transport.platform()
                        );
                        Some(self.transport.render(UNSENT_REST, Format::Plain)?)
                    }
                };
                let progress = &self.state.topics[index].progress[progress_index];
                let (first, total_chunks) = (progress.chunks, progress.total_chunks);
                if first == total_chunks {
                    if let Some(key) = reminder {
                        let _ = self.reminder_receipt(key, "uncertain", agent);
                    }
                    self.save()?;
                }
                for chunk in first..total_chunks {
                    self.active()?;
                    if sent == CHUNKS_PER_DRAIN {
                        self.save()?;
                        return Ok(Drained::Partly);
                    }
                    if let Some(key) = reminder
                        && !self.reminder_eligible(key, agent)?
                    {
                        self.reminder_receipt(key, "suppressed", agent)?;
                        self.state.topics[index].progress[progress_index].chunks = total_chunks;
                        self.save()?;
                        break;
                    }
                    self.state.topics[index].pending = Some(Pending::Reply {
                        message_id: message.id.clone(),
                        chunk,
                        started_ms: Some(chrono::Utc::now().timestamp_millis()),
                    });
                    self.save()?;
                    self.active()?;
                    // A quiet turn's reply shows as any does, without a sound.
                    self.transport.unrecorded().set_quiet(agent.quiet);
                    self.transport
                        .unrecorded()
                        .set_routine(agent.quiet && !agent.quiet_schedule);
                    // Once a reply, however many parts it takes.
                    self.transport
                        .unrecorded()
                        .set_flagged(agent.flagged && chunk == 0);
                    self.transport
                        .unrecorded()
                        .set_record(message.record.clone());
                    // The marks reset whatever the send does, errors from
                    // reaching the transport included.
                    let delivery = (|| -> Result<()> {
                        let part = match &given_up {
                            Some(line) => line.first(),
                            None => parts.get(chunk),
                        };
                        if let Some(part) = part {
                            if self.transport.status_root().is_some() {
                                self.delivery()?
                                    .send_tracked(&destination, part)
                                    .and_then(|id| {
                                        ensure!(bounded(&id, 256), "Invalid final message receipt");
                                        if chunk == 0 {
                                            self.remember_reply(index, &anchor, &id);
                                        }
                                        self.state.topics[index].latest_reply = Some(id);
                                        Ok(())
                                    })
                            } else {
                                self.delivery()?.send(&destination, part)
                            }
                        } else if let Some(image) = images.get(chunk - parts.len()) {
                            self.delivery()?.send_image(&destination, image, None)
                        } else {
                            self.effect()?.send_media(
                                &destination,
                                &anchor,
                                &videos[chunk - parts.len() - images.len()],
                            )
                        }
                    })();
                    self.transport.unrecorded().set_quiet(false);
                    self.transport.unrecorded().set_routine(false);
                    self.transport.unrecorded().set_flagged(false);
                    self.transport.unrecorded().set_record(None);
                    if let Err(error) = delivery {
                        eprintln!(
                            "{} reply delivery failed ({})",
                            self.transport.platform(),
                            crate::diagnostic(&error)
                        );
                        let (refused, _) = progress_failure(&error);
                        if let Some(Some(delay)) = refused {
                            // Nothing was delivered, so sending it later is not a replay.
                            self.state.topics[index].pending = None;
                            self.save()?;
                            self.reply_retry.insert(
                                self.state.topics[index].conversation_key.clone(),
                                after(delay),
                            );
                            return Ok(Drained::Partly);
                        }
                        if let Some(key) = reminder {
                            // The durable Pending::Reply remains authoritative even
                            // if recording the independent hub receipt also fails.
                            let _ = self.reminder_receipt(key, "uncertain", agent);
                        }
                        // Refused outright, a chunk would fail again: skip it alone.
                        // An unconfirmed tool image must not hold the final answer
                        // back: consume its whole message now, never replaying it.
                        let skipped = if refused.is_some() {
                            chunk + 1
                        } else if message.final_reference.is_none()
                            && message.text.trim().is_empty()
                        {
                            total_chunks
                        } else {
                            bail!(
                                "Agent reply delivery outcome is uncertain; it will not be replayed"
                            );
                        };
                        let progress = &mut self.state.topics[index].progress[progress_index];
                        if given_up.is_some() {
                            progress.chunks = skipped;
                        } else {
                            rendering.record(progress, skipped);
                        }
                        self.state.topics[index].pending = None;
                        self.save()?;
                        if skipped == total_chunks {
                            break;
                        }
                        continue;
                    }
                    if parts.is_empty()
                        && given_up.is_none()
                        && message.final_reference.is_some()
                        && self.transport.status_root().is_some()
                    {
                        // Images have no tracked receipt; a newer image-only final
                        // must not advertise an older text final as the latest reply.
                        self.state.topics[index].latest_reply = None;
                    }
                    let progress = &mut self.state.topics[index].progress[progress_index];
                    if given_up.is_some() {
                        progress.chunks = chunk + 1;
                    } else {
                        rendering.record(progress, chunk + 1);
                    }
                    self.state.topics[index].pending = None;
                    if chunk + 1 == total_chunks
                        && let Some(reference) = &message.final_reference
                    {
                        reference.validate()?;
                        ensure!(
                            sandboxes::final_belongs(reference, agent),
                            "Final reference identity mismatch"
                        );
                        self.state.topics[index].final_reference = Some(reference.clone());
                    }
                    self.save()?;
                    sent += 1;
                    if chunk + 1 == total_chunks
                        && message.final_reference.is_some()
                        && let Some(key) = reminder
                    {
                        let told = if given_up.is_some() {
                            "uncertain"
                        } else {
                            "delivered"
                        };
                        self.reminder_receipt(key, told, agent)?;
                    }
                }
            }
            let previous = self.state.topics[index].cursor.as_deref();
            ensure!(
                !batch.has_more || previous != Some(batch.cursor.as_str()),
                "Agent final reply cursor did not advance"
            );
            if cursor_changed || support_changed || !self.state.topics[index].progress.is_empty() {
                self.state.topics[index].cursor = Some(batch.cursor);
                self.state.topics[index].progress.clear();
                self.personal_finals
                    .retain(|(conversation, _), _| conversation != &agent.conversation_key);
                self.outbound_finals
                    .retain(|(conversation, _), _| conversation != &agent.conversation_key);
                self.save()?;
            }
            if !batch.has_more {
                return Ok(if batch.held_until_ms.is_some() {
                    Drained::Held
                } else {
                    Drained::All
                });
            }
        }
        Ok(Drained::Partly)
    }
}

/// Takes the place of what a reply given up part-way still had to say.
pub(super) const UNSENT_REST: &str =
    "The rest of this reply could not be sent. The agent's conversation has it whole.";

/// A reply as it renders now, to go on with one sent in part: its text, the task list the Master's
/// chat adds, notes, images, then files.
struct Rendering {
    /// A checksum of each chunk but the list's.
    marks: Vec<String>,
    /// The list's chunks, among all.
    list: std::ops::Range<usize>,
    /// The list's checksum, empty without one.
    footer: String,
    total: usize,
}

impl Rendering {
    /// `parts` are the text's `text_parts`, then the notes.
    fn new(
        parts: &[crate::Rendered],
        footer: &[crate::Rendered],
        text_parts: usize,
        images: &[Image],
        files: &[crate::Attached],
    ) -> Result<Self> {
        let mut marks = Vec::with_capacity(parts.len() + images.len() + files.len());
        for part in parts {
            marks.push(fingerprint(std::slice::from_ref(part), &[])?);
        }
        for image in images {
            marks.push(fingerprint(&[], std::slice::from_ref(image))?);
        }
        marks.extend(files.iter().map(|file| file.blob.id.clone()));
        Ok(Self {
            total: marks.len() + footer.len(),
            marks,
            list: text_parts..text_parts + footer.len(),
            footer: if footer.is_empty() {
                String::new()
            } else {
                fingerprint(footer, &[])?
            },
        })
    }

    fn checksum(marks: &[String]) -> String {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(marks.join("\n")))
    }

    /// Saves that the first `chunks` are sent, or left out.
    fn record(&self, progress: &mut Progress, chunks: usize) {
        let listed = chunks.clamp(self.list.start, self.list.end) - self.list.start;
        progress.chunks = chunks;
        progress.total_chunks = self.total;
        progress.fingerprint = Self::checksum(&self.marks[..chunks - listed]);
        progress.listed = listed;
        progress.footer = self.footer.clone();
    }

    /// The chunk a reply sent in part goes on from. None when what was sent is no longer how the
    /// reply begins, so what is still to send is not known.
    fn resume_at(&self, sent: &Progress) -> Option<usize> {
        if sent.chunks == 0 {
            return Some(0);
        }
        let others = sent.chunks - sent.listed;
        if Self::checksum(self.marks.get(..others)?) != sent.fingerprint {
            return None;
        }
        if others > self.list.start {
            return Some(others + self.list.len());
        }
        if sent.listed == 0 {
            return Some(others);
        }
        // Text now stands where the list was sent.
        if others < self.list.start {
            return None;
        }
        // The rest of a list sent in part is left out: another would not go on from it.
        Some(if sent.footer == self.footer {
            others + sent.listed
        } else {
            self.list.end
        })
    }
}

/// The longest wait a service's refusal is taken at.
const LONGEST_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// When `delay` is over; one past what the clock counts ends with [`LONGEST_WAIT`].
fn after(delay: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(delay).unwrap_or(now + LONGEST_WAIT)
}

/// How far [`Router::drain_replies`] got.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Drained {
    /// Every reply its agent wrote.
    All,
    /// All but one its worker holds back, as the agent may yet go on past it.
    Held,
    /// More are ready: the next tick goes on.
    Partly,
}

/// The first wait after a failed progress delivery; it doubles up to the cap.
const PROGRESS_RETRY: Duration = Duration::from_secs(2);
const PROGRESS_RETRY_MAX: Duration = Duration::from_secs(300);
/// The least time between edits of a running turn's progress; `VENDETTA_TEST_PROGRESS_EDIT_MS`
/// in a test.
const PROGRESS_EDIT: Duration = Duration::from_secs(2);

/// Whether the platform refused the request (with its retry delay, if any),
/// and whether the message to edit is gone. Anything else may have landed.
fn progress_failure(error: &anyhow::Error) -> (Option<Option<Duration>>, bool) {
    if error.downcast_ref::<crate::MessageGone>().is_some() {
        return (None, true);
    }
    if let Some(refused) = error.downcast_ref::<crate::Refused>() {
        return (Some(refused.retry_after), false);
    }
    if let Some(limited) = error.downcast_ref::<crate::RateLimited>() {
        return (Some(Some(limited.0)), false);
    }
    // Discord answers 404 for a deleted message and 403 for a lost channel; a
    // new message reaches a live channel and is refused by a lost one.
    if error.downcast_ref::<crate::RejectedScope>().is_some() {
        return (None, true);
    }
    (None, false)
}

/// The most text one reply carries; a worker splits longer replies into parts below it.
pub(crate) const MAX_REPLY_TEXT: usize = 256 * 1024;

/// A reply's text past [`MAX_REPLY_TEXT`], cut on a character boundary with one line
/// saying so: delivered cut, never refusing its batch and every later reply of its agent.
pub(crate) fn cut_reply(text: &mut String) {
    if text.len() <= MAX_REPLY_TEXT {
        return;
    }
    let said = format!(
        "\n\n_Cut here: the reply was {} KiB, past the {} KiB a reply carries; the rest is in the agent's terminal._",
        text.len().div_ceil(1024),
        MAX_REPLY_TEXT / 1024
    );
    let mut end = MAX_REPLY_TEXT - said.len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str(&said);
}

/// What a tool line's key is bracketed by in the text.
fn edit_mark(key: &str) -> String {
    let mark = crate::app_wire::EDIT_MARK;
    format!("{mark}{key}{mark}")
}

/// A change the worker sent within the bounds a client reads.
fn shown_edit(edit: &crate::app_wire::LiveEdit) -> bool {
    !edit.key.is_empty()
        && edit.key.len() <= 32
        && edit.key.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && edit.files.len() <= 6
        && edit.files.iter().all(|file| {
            bounded(&file.path, 1024)
                && file.lines.len() <= 40
                && file.lines.iter().all(|line| line.len() <= 1024)
        })
}

/// A change replaces the held one of its key; one without files only moves
/// the status, and for none held, says nothing.
fn merge_edit(held: &mut Vec<crate::app_wire::LiveEdit>, edit: crate::app_wire::LiveEdit) {
    match held.iter_mut().find(|known| known.key == edit.key) {
        Some(known) => {
            known.status = edit.status;
            if !edit.files.is_empty() {
                known.files = edit.files;
            }
        }
        None if !edit.files.is_empty() => {
            held.push(edit);
            if held.len() > 96 {
                held.remove(0);
            }
        }
        None => {}
    }
}

/// The page of the agent's full uncommitted changes, where its change is
/// one the diff plugin shows: `vendetta://page/diff/work-ID`.
fn work_link(agent: &Agent) -> Option<String> {
    let change = agent
        .annotations
        .values()
        .find_map(|keys| keys.get(vendetta_protocol::agent::CHANGE)?.as_str())?;
    let id = change.strip_prefix("vendetta://page/diff/change-")?;
    let id = match id.rsplit_once("-r") {
        Some((id, revision)) if revision.bytes().all(|byte| byte.is_ascii_digit()) => id,
        _ => id,
    };
    Some(format!("vendetta://page/diff/work-{id}"))
}

fn shown_tool(tool: &crate::app_wire::ToolCall) -> bool {
    bounded(&tool.name, 256)
        && tool
            .detail
            .as_deref()
            .is_none_or(|detail| bounded(detail, 1024))
}
