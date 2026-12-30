//! Fake chat transport and status drawing for the shared router test harness.

use super::super::*;
use super::{Harness, destination, worker::on_disk};
use crate::Capabilities;
use parking_lot::Mutex;

pub struct FakeTransport(pub Arc<Mutex<Harness>>);

/// Status cards and the dashboard as plain data, for tests that do not read
/// how a platform draws them.
pub struct PlainDrawing;

impl crate::StatusDrawing for PlainDrawing {
    fn card(&self, entry: &crate::StatusEntry) -> crate::Rendered {
        plain(json!([plain_entry(entry)]))
    }
    fn dashboard(
        &self,
        entries: &[crate::StatusEntry],
        health: &crate::DashboardHealth,
    ) -> Vec<crate::Rendered> {
        vec![plain(json!({
            "entries": entries.iter().map(plain_entry).collect::<Vec<_>>(),
            "observed_ms": health.observed_ms, "available": health.available,
        }))]
    }
    fn view(
        &self,
        entries: &[crate::StatusEntry],
        health: &crate::DashboardHealth,
        filter: &str,
        page: usize,
    ) -> crate::Rendered {
        plain(json!({
            "entries": entries.iter().map(plain_entry).collect::<Vec<_>>(),
            "observed_ms": health.observed_ms, "filter": filter, "page": page,
        }))
    }
    fn inactive_dashboard(&self, first_url: Option<&str>) -> crate::Rendered {
        plain(json!({"inactive": first_url}))
    }
    fn action(&self, data: &str) -> Option<crate::DashboardAction> {
        if data == "d:refresh" {
            return Some(crate::DashboardAction::Refresh);
        }
        let (filter, page) = data.strip_prefix("d:view:")?.split_once(':')?;
        Some(crate::DashboardAction::View {
            filter: filter.into(),
            page: page.parse().ok()?,
        })
    }
}

fn plain(payload: Value) -> crate::Rendered {
    crate::Rendered { payload }
}

fn plain_entry(entry: &crate::StatusEntry) -> Value {
    json!({
        "project": entry.project, "title": entry.title, "provider": entry.provider,
        "kind": entry.kind.label(), "detail": entry.detail, "updated_ms": entry.updated_ms,
        "channel_url": entry.channel_url, "latest_url": entry.latest_url,
        "control_token": entry.control_token, "can_stop": entry.can_stop,
    })
}

impl Transport for FakeTransport {
    fn owner_not_done(&self, _: &Destination) -> bool {
        self.0.lock().owner_not_done
    }
    fn capabilities(&self) -> Capabilities {
        // Read before the lock below: `platform` takes it too.
        let platform = self.platform();
        let state = self.0.lock();
        Capabilities {
            groups_projects: state.groups_projects,
            owner_chat: crate::owner_chat(platform),
            deletes_unconfirmed: platform == "discord",
            settles_unbound_deletions: platform == "telegram",
            stop_guards_state: platform != "discord",
            retries_voice: matches!(platform, "telegram" | "discord"),
            silent_renames: state.silent_renames,
            shows_from_memory: state.shows_from_memory,
            question_cards: state.question_cards,
            approval_buttons: state.approval_buttons,
            takes_files: state.takes_files,
            shows_pages: state.shows_pages,
            opens_missed: state.opens_missed,
            away_from_worker: state.away_from_worker,
            gives_again: state.gives_again,
            own_alone: state.own_alone,
            ..Capabilities::default()
        }
    }
    fn page_link(&self, page: &str) -> Option<String> {
        let shown = self.0.lock().shows_pages;
        shown.then(|| format!("https://own.ts.net/?page={page}"))
    }
    fn status_drawing(&self) -> Option<Arc<dyn crate::StatusDrawing>> {
        let harness = self.0.lock();
        harness.status_enabled.then(|| {
            harness
                .drawing
                .clone()
                .unwrap_or_else(|| Arc::new(PlainDrawing))
        })
    }
    fn topic_word(&self) -> &'static str {
        if self.0.lock().telegram {
            "Telegram topic"
        } else {
            "topic"
        }
    }
    fn acknowledge_input(
        &mut self,
        destination: &Destination,
        message_id: &str,
        outcome: InputOutcome,
    ) -> Result<()> {
        let mut harness = self.0.lock();
        if let Some(path) = &harness.acknowledgment_state_path {
            let state: State = on_disk(path)?;
            assert!(state.update.is_none());
            assert!(state.offset.is_some());
            assert!(
                !state
                    .topics
                    .iter()
                    .any(|topic| { matches!(topic.pending, Some(Pending::Input { .. })) })
            );
        }
        harness
            .acknowledgments
            .push((destination.clone(), message_id.into(), outcome));
        ensure!(!harness.fail_acknowledgment, "Reaction receipt lost");
        Ok(())
    }
    fn bot_username(&self) -> Option<&str> {
        Some("owned_bot")
    }

    fn status_root(&self) -> Option<Destination> {
        self.0.lock().status_enabled.then(|| destination(None))
    }
    fn set_chats(&mut self, chats: &[crate::Chat]) {
        self.0.lock().chats = Some(chats.to_vec());
    }
    fn set_quiet(&mut self, quiet: bool) {
        self.0.lock().quiet = quiet;
    }
    fn set_routine(&mut self, routine: bool) {
        self.0.lock().routine = routine;
    }
    fn set_flagged(&mut self, flagged: bool) {
        self.0.lock().flagged = flagged;
    }
    fn set_alerting(&mut self, alerting: bool) {
        self.0.lock().alerting = alerting;
    }
    fn status_link(&self, destination: &Destination, message_id: Option<&str>) -> Option<String> {
        self.0.lock().status_enabled.then(|| {
            format!(
                "https://discord.com/channels/1/{}{}",
                destination.thread.as_deref().unwrap_or("2"),
                message_id.map(|id| format!("/{id}")).unwrap_or_default()
            )
        })
    }
    fn create_status(
        &mut self,
        destination: &Destination,
        message: &crate::Rendered,
    ) -> Result<crate::StatusCreateOutcome> {
        let mut harness = self.0.lock();
        if let Some(path) = &harness.status_state_path {
            let state: State = on_disk(path)?;
            let receipt = if destination.thread.is_some() {
                state
                    .topics
                    .iter()
                    .find(|topic| topic.destination.as_ref() == Some(destination))
                    .and_then(|topic| topic.card.as_ref())
                    .unwrap()
            } else {
                &state
                    .dashboard
                    .iter()
                    .find(|page| page.receipt.creating)
                    .unwrap()
                    .receipt
            };
            assert!(receipt.creating && receipt.message_id.is_none());
        }
        harness
            .status_creates
            .push((destination.clone(), message.payload.clone()));
        ensure!(
            !harness.fail_status_before_dispatch,
            "Status request not dispatched"
        );
        if let Some(delay) = harness.defer_status_create {
            return Ok(crate::StatusCreateOutcome::Deferred(delay));
        }
        if harness.fail_status_create {
            return Ok(crate::StatusCreateOutcome::Uncertain);
        }
        Ok(crate::StatusCreateOutcome::Created(format!(
            "status-{}",
            harness.status_creates.len()
        )))
    }
    fn reconcile_status(
        &mut self,
        destination: &Destination,
        id: &str,
        message: &crate::Rendered,
    ) -> Result<bool> {
        let mut harness = self.0.lock();
        if let Some(path) = &harness.status_state_path {
            let state: State = on_disk(path)?;
            assert!(
                state
                    .topics
                    .iter()
                    .filter_map(|topic| topic.card.as_ref())
                    .chain(state.dashboard.iter().map(|page| &page.receipt))
                    .any(|receipt| receipt.message_id.as_deref() == Some(id) && !receipt.creating)
            );
        }
        harness
            .status_reads
            .push((destination.clone(), id.into(), message.payload.clone()));
        ensure!(!harness.fail_status_read, "Status read unavailable");
        Ok(!std::mem::take(&mut harness.missing_status))
    }
    fn platform(&self) -> &str {
        let harness = self.0.lock();
        if harness.telegram {
            "telegram"
        } else if harness.discord {
            "discord"
        } else {
            "fake"
        }
    }
    fn account(&self) -> &str {
        "account"
    }
    fn owner(&self) -> &str {
        "owner"
    }
    fn poll(
        &mut self,
        offset: Option<i64>,
        _destinations: &[Destination],
        _history: &[HistoryCursor],
    ) -> Result<Vec<Incoming>> {
        let mut harness = self.0.lock();
        let new = |sequence: i64| offset.is_none_or(|offset| sequence >= offset);
        if harness.updates.iter().any(|update| new(update.0))
            || harness
                .rich_updates
                .iter()
                .any(|update| new(update.sequence))
        {
            harness.handed_over();
        }
        let text = harness
            .updates
            .iter()
            .filter(|(sequence, _, _, _)| new(*sequence))
            .map(|(sequence, text, destination, authorized)| Incoming {
                sequence: *sequence,
                message_id: Some(format!("owner-message-{sequence}")),
                text: Some(text.clone()),
                authorized: *authorized,
                ..Incoming::new(destination.clone())
            });
        Ok(text
            .chain(
                harness
                    .rich_updates
                    .iter()
                    .filter(|update| new(update.sequence))
                    .cloned(),
            )
            .collect())
    }
    fn created_cursor(&self, _destination: &Destination) -> Option<HistoryCursor> {
        None
    }
    fn create_group(&mut self, project: &str, _name: &str) -> Result<String> {
        let mut harness = self.0.lock();
        let path = harness.group_state_path.as_ref().expect("group state path");
        let state: State = serde_json::from_slice(&fs::read(path)?).unwrap();
        assert!(
            state
                .projects
                .iter()
                .any(|group| group.project == project && group.id.is_none())
        );
        harness.group_creates.push(project.into());
        if let Some(stop) = &harness.stop_after_group {
            stop.store(true, Ordering::Release);
        }
        ensure!(
            harness.fail_group.as_deref() != Some(project),
            "lost category receipt"
        );
        Ok(harness
            .group_receipt
            .clone()
            .unwrap_or_else(|| format!("group-{}", harness.group_creates.len())))
    }
    fn arrange_group(
        &mut self,
        group: &str,
        project: &str,
        rename: bool,
        first: bool,
    ) -> Result<()> {
        self.0
            .lock()
            .arranged_groups
            .push((group.into(), project.into(), rename, first));
        Ok(())
    }
    fn move_chats(&mut self, from: &str, into: &str, threads: Option<&[String]>) -> Result<bool> {
        self.0
            .lock()
            .moved_chats
            .push((from.into(), into.into(), threads.map(<[String]>::to_vec)));
        Ok(true)
    }
    fn place_first(&mut self, destination: &Destination) -> Result<()> {
        self.0.lock().placed_first.push(destination.clone());
        Ok(())
    }
    fn opened_unnamed(&mut self) -> Vec<Destination> {
        self.0.lock().opened_unnamed.clone()
    }
    fn opened_for(&mut self, agent: &Agent) -> crate::Opened {
        self.0
            .lock()
            .opened
            .get(&agent.process_key)
            .cloned()
            .unwrap_or(crate::Opened::None)
    }
    fn create(&mut self, _name: &str, group: Option<&str>) -> Result<Destination> {
        let mut harness = self.0.lock();
        harness.record_effect("create");
        if harness.groups_projects {
            let path = harness.group_state_path.as_ref().expect("group state path");
            let state: State = serde_json::from_slice(&fs::read(path)?).unwrap();
            assert!(group.is_some());
            assert!(
                state
                    .projects
                    .iter()
                    .any(|entry| entry.id.as_deref() == group)
            );
        } else {
            assert!(group.is_none());
        }
        harness.creates += 1;
        ensure!(!harness.fail_create, "lost create receipt");
        let mut destination = destination(Some(&harness.creates.to_string()));
        destination.group = harness
            .destination_group
            .clone()
            .unwrap_or_else(|| group.map(str::to_owned));
        Ok(destination)
    }
    fn rename(&mut self, _destination: &Destination, name: &str) -> Result<RenameOutcome> {
        let mut harness = self.0.lock();
        harness.record_effect(&format!("rename {name}"));
        harness.rename_reads += 1;
        ensure!(!harness.fail_rename_read, "pre-dispatch read failed");
        harness.renamed.push(name.into());
        if let Some(path) = &harness.break_store_on_rename {
            fs::write(path, b"external repair in progress").unwrap();
        }
        if let Some(stop) = &harness.stop_after_rename {
            stop.store(true, Ordering::Release);
        }
        Ok(harness
            .rename_outcomes
            .pop_front()
            .unwrap_or(RenameOutcome::Applied))
    }
    fn confirm_rename(&mut self, _destination: &Destination, name: &str) -> Result<bool> {
        let mut harness = self.0.lock();
        harness.confirmed_names.push(name.into());
        ensure!(!harness.fail_confirm, "confirmation read failed");
        Ok(harness.remote_name.as_deref() == Some(name))
    }
    fn delete_topic(&mut self, destination: &Destination) -> Result<()> {
        let mut harness = self.0.lock();
        harness.deleted_topics.push(destination.clone());
        harness.lifecycle.push("deleted");
        ensure!(!harness.fail_delete, "lost topic deletion receipt");
        Ok(())
    }
    fn render(&self, text: &str, format: Format) -> Result<Vec<crate::Rendered>> {
        let unmade = self.0.lock().fail_render_of;
        ensure!(!unmade.is_some_and(|of| text.contains(of)), "Not rendered");
        if self.0.lock().status_enabled && text.trim().is_empty() {
            return Ok(Vec::new());
        }
        let (parts, markdown): (Vec<_>, _) = match format {
            Format::Plain if self.0.lock().paginate_plain => {
                let mut parts = Vec::new();
                let mut start = 0;
                let mut units = 0;
                for (offset, ch) in text.char_indices() {
                    if units + ch.len_utf16() > 4096 {
                        parts.push(&text[start..offset]);
                        start = offset;
                        units = 0;
                    }
                    units += ch.len_utf16();
                }
                parts.push(&text[start..]);
                (parts, false)
            }
            Format::Plain | Format::Question => (vec![text], false),
            Format::Markdown => (text.split('|').collect(), true),
        };
        Ok(parts
            .into_iter()
            .map(|text| crate::Rendered {
                payload: json!({"text": text, "markdown": markdown}),
            })
            .collect())
    }
    fn render_final(
        &self,
        text: &str,
        _anchor: &str,
        home: &super::super::pages::Home,
    ) -> Result<Vec<crate::Rendered>> {
        self.0.lock().page_homes.push(home.clone());
        self.render(text, crate::Format::Markdown)
    }
    fn render_progress(&self, text: &str) -> Result<crate::Rendered> {
        Ok(crate::Rendered {
            payload: json!({"text":text,"markdown":false}),
        })
    }
    fn render_progress_edits(
        &self,
        text: &str,
        edits: &[crate::app_wire::LiveEdit],
        link: Option<&str>,
    ) -> Result<crate::Rendered> {
        Ok(crate::Rendered {
            payload: json!({"text":text,"markdown":false,"edits":edits,"edits_link":link}),
        })
    }
    fn send_tracked(
        &mut self,
        destination: &Destination,
        message: &crate::Rendered,
    ) -> Result<String> {
        self.send(destination, message)?;
        let mut harness = self.0.lock();
        let id = harness.send_attempts.to_string();
        harness.tracked.push((destination.clone(), id.clone()));
        Ok(id)
    }
    fn root_chat(&self) -> Option<Destination> {
        self.0.lock().root.clone()
    }
    fn shows_message(&self, _destination: &Destination, id: &str) -> Option<bool> {
        Some(self.0.lock().shown.as_ref()?.contains(id))
    }
    fn shows_any(&self, _destination: &Destination) -> Option<bool> {
        Some(!self.0.lock().shown.as_ref()?.is_empty())
    }
    fn is_newest(&self, destination: &Destination, id: &str) -> Option<bool> {
        let harness = self.0.lock();
        let newest = harness
            .tracked
            .iter()
            .rev()
            .find(|(to, _)| to == destination)
            .is_some_and(|(_, newest)| newest == id);
        Some(newest && !harness.posted_since)
    }
    fn show_progress(
        &mut self,
        destination: &Destination,
        progress: Option<&crate::app_wire::Progress>,
    ) {
        self.0
            .lock()
            .strips
            .push((destination.clone(), serde_json::to_value(progress).unwrap()));
    }
    fn input_delivery(
        &mut self,
        destination: &Destination,
        message_id: &str,
        delivery: Option<crate::app_wire::Receipt>,
    ) -> Result<bool> {
        let mut harness = self.0.lock();
        if !harness.holds_behind_questions {
            return Ok(false);
        }
        let shown = harness.input_deliveries.iter().rev();
        let last = shown.clone().find(|(id, _)| id == message_id).cloned();
        if delivery.is_none()
            && last.is_some_and(|(_, last)| last != Some(crate::app_wire::Receipt::Waiting))
        {
            return Ok(false);
        }
        harness.delivered_to = Some(destination.clone());
        harness.input_deliveries.push((message_id.into(), delivery));
        Ok(true)
    }
    fn input_cancellable(&mut self, _destination: &Destination, message_id: &str) -> Result<bool> {
        let mut harness = self.0.lock();
        if !harness.holds_behind_questions {
            return Ok(false);
        }
        if !harness.shows_waiting(message_id) {
            return Ok(false);
        }
        harness.cancellables.push(message_id.into());
        Ok(true)
    }
    fn input_waits(
        &mut self,
        _destination: &Destination,
        message_id: &str,
        why: &str,
    ) -> Result<bool> {
        let mut harness = self.0.lock();
        if !harness.holds_behind_questions {
            return Ok(false);
        }
        // As the apps: a reason only for a message that is marked waiting.
        if !harness.shows_waiting(message_id) {
            return Ok(false);
        }
        harness.waits.push((message_id.into(), why.into()));
        Ok(true)
    }
    fn edit(
        &mut self,
        destination: &Destination,
        id: &str,
        message: &crate::Rendered,
    ) -> Result<()> {
        let mut harness = self.0.lock();
        harness.record_effect("edit");
        harness
            .edits
            .push((destination.clone(), id.into(), message.payload.clone()));
        ensure!(
            !harness.fail_edit
                && !harness.fail_edit_only
                && harness.fail_edit_at != Some(harness.edits.len()),
            "lost edit receipt"
        );
        match harness.edit_failure {
            Some("gone") => Err(anyhow::Error::new(crate::MessageGone)
                .context("Telegram editMessageText refused (400): message to edit not found")),
            Some("refused") => Err(anyhow::Error::new(crate::Refused {
                retry_after: Some(Duration::from_secs(7)),
            })
            .context("Telegram editMessageText rate limited; not retried")),
            Some(_) => {
                bail!("Telegram editMessageText transport failure; outcome may be uncertain")
            }
            None => Ok(()),
        }
    }
    fn settle_approval(
        &mut self,
        destination: &Destination,
        id: &str,
        decision: crate::app_wire::ApprovalDecision,
        answerable: Option<crate::app_wire::Answerable>,
    ) -> Result<()> {
        let mut harness = self.0.lock();
        harness.settled.push((id.into(), decision));
        if let Some(answerable) = answerable {
            harness.unanswerable.push((id.into(), answerable));
        }
        drop(harness);
        self.clear_keyboard(destination, id)
    }
    fn clear_unanswerable(
        &mut self,
        destination: &Destination,
        id: &str,
        answerable: crate::app_wire::Answerable,
    ) -> Result<()> {
        self.0.lock().unanswerable.push((id.into(), answerable));
        self.clear_keyboard(destination, id)
    }
    fn clear_keyboard(&mut self, destination: &Destination, id: &str) -> Result<()> {
        let mut harness = self.0.lock();
        harness
            .cleared_keyboards
            .push((destination.clone(), id.into()));
        ensure!(!harness.fail_edit, "lost keyboard edit receipt");
        Ok(())
    }
    fn send(&mut self, destination: &Destination, message: &crate::Rendered) -> Result<()> {
        let mut harness = self.0.lock();
        let text = message.payload["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        harness.record_effect(&format!("send {text}"));
        // Discord refuses a control it does not route, before any request.
        if harness.discord
            && let Some(valid) = harness.discord_callbacks
        {
            for row in message.payload["reply_markup"]["inline_keyboard"]
                .as_array()
                .into_iter()
                .flatten()
            {
                for button in row.as_array().into_iter().flatten() {
                    let id = button["callback_data"].as_str().unwrap_or_default();
                    ensure!(valid(id), "Unexpected Discord action");
                }
            }
        }
        harness.send_attempts += 1;
        ensure!(
            harness.fail_send_at != Some(harness.send_attempts),
            "lost delivery receipt"
        );
        if let Some((attempt, retry_after)) = harness.refuse_send_at
            && attempt == harness.send_attempts
        {
            if let Some(delay) = retry_after.filter(|_| harness.discord) {
                return Err(crate::RateLimited(delay).into());
            }
            return Err(crate::Refused { retry_after }.into());
        }
        harness.sent.push(message.payload.clone());
        harness.sent_chats.push(destination.clone());
        let quiet = harness.quiet;
        harness.sent_quiet.push(quiet);
        let routine = harness.routine;
        harness.sent_routine.push(routine);
        let flagged = harness.flagged;
        harness.sent_flagged.push(flagged);
        let alerting = harness.alerting;
        harness.sent_alerting.push(alerting);
        if let Some(stop) = &harness.stop_after_send {
            stop.store(true, Ordering::Release);
        }
        Ok(())
    }
    fn kept_file(&mut self, document: &vendetta_media::RemoteDocument) -> Result<PathBuf> {
        self.0
            .lock()
            .kept_files
            .get(&document.id)
            .cloned()
            .context("The file is no longer kept")
    }
    fn download_document(&mut self, document: &vendetta_media::RemoteDocument) -> Result<Vec<u8>> {
        let mut harness = self.0.lock();
        harness.document_downloads += 1;
        if let Some(agents) = harness.after_document.take() {
            harness.agents = agents;
        }
        if let Some(question) = harness.after_document_question.take() {
            harness.questions.insert("live-a".into(), question);
        }
        harness
            .documents
            .get(&document.id)
            .cloned()
            .context("Missing document")
    }
    fn download(&mut self, photo: &vendetta_media::RemotePhoto) -> Result<vendetta_media::Image> {
        self.0.lock().photo_downloads += 1;
        let bytes = self
            .0
            .lock()
            .photos
            .get(&photo.id)
            .cloned()
            .context("Unknown fixture photo")?;
        vendetta_media::Image::from_bytes(bytes)
    }
    fn keep(&mut self, owed: &[i64]) {
        self.0.lock().kept = owed.to_vec();
    }
    fn input_lost(&mut self, _: &Destination, message: &str, request: &str) -> Result<crate::Lost> {
        let mut harness = self.0.lock();
        harness.lost.push(request.into());
        if !harness.gives_again {
            return Ok(crate::Lost::Asked);
        }
        let mut updates = harness.rich_updates.iter();
        let had = updates.find(|update| update.message_id.as_deref() == Some(message));
        Ok(had.map_or(crate::Lost::Gone, |update| {
            crate::Lost::Here(Box::new(update.clone()))
        }))
    }
    fn keep_recordings(&mut self, message_id: &str, voices: &[String]) {
        let mut harness = self.0.lock();
        harness.recordings.insert(message_id.into(), voices.into());
    }
    fn let_go_recordings(&mut self, message_id: &str) {
        self.0.lock().recordings.remove(message_id);
    }
    fn kept_recordings(&mut self) -> Vec<String> {
        self.0.lock().recordings.keys().cloned().collect()
    }
    fn download_voice(
        &mut self,
        voice: &vendetta_media::RemoteVoice,
    ) -> Result<vendetta_transcription::Audio> {
        let mut harness = self.0.lock();
        harness.voice_downloads += 1;
        if harness.oversized_voice {
            return Err(crate::OversizedVoice("This voice note is over 20 MB".into()).into());
        }
        let bytes = harness
            .voices
            .get(&voice.id)
            .cloned()
            .context("Unknown fixture voice")?;
        vendetta_transcription::Audio::from_bytes(bytes)
    }
    fn max_file_bytes(&self) -> Option<u64> {
        let harness = self.0.lock();
        Some(
            harness
                .linked_files
                .as_ref()
                .map(|files| files.limit())
                .unwrap_or_else(|| harness.linked_file_limit.unwrap_or(1024)),
        )
    }
    fn media_decision(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        path: &std::path::Path,
    ) -> Option<std::result::Result<crate::app_wire::BlobRef, vendetta_media::video::Refusal>> {
        self.0
            .lock()
            .linked_files
            .as_ref()
            .and_then(|files| files.decided(anchor, path))
    }
    fn pin_media(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &std::path::Path,
    ) -> std::result::Result<crate::app_wire::BlobRef, vendetta_media::video::Refusal> {
        let mut harness = self.0.lock();
        let limit = harness.linked_file_limit.unwrap_or(1024);
        harness
            .linked_files
            .get_or_insert_with(|| crate::linked_files::LinkedFiles::new(limit))
            .pin(anchor, kind, path)
    }
    fn pin_staged_media(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        kind: vendetta_media::video::Linked,
        path: &std::path::Path,
        source: tempfile::TempPath,
    ) -> std::result::Result<crate::app_wire::BlobRef, vendetta_media::video::Refusal> {
        let mut harness = self.0.lock();
        let limit = harness.linked_file_limit.unwrap_or(1024);
        harness
            .linked_files
            .get_or_insert_with(|| crate::linked_files::LinkedFiles::new(limit))
            .pin_staged(anchor, kind, path, source)
    }
    fn record_media_refusal(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        path: &std::path::Path,
        refusal: vendetta_media::video::Refusal,
    ) {
        let mut harness = self.0.lock();
        let limit = harness.linked_file_limit.unwrap_or(1024);
        harness
            .linked_files
            .get_or_insert_with(|| crate::linked_files::LinkedFiles::new(limit))
            .record_refusal(anchor, path, refusal);
    }
    fn send_media(
        &mut self,
        _destination: &Destination,
        anchor: &str,
        media: &crate::Attached,
    ) -> Result<()> {
        let mut harness = self.0.lock();
        let file = harness
            .linked_files
            .as_ref()
            .context("nothing pinned")?
            .read(anchor, &media.blob)?;
        harness
            .sent_files
            .push((file.name, file.bytes, media.label.clone()));
        Ok(())
    }
    fn send_image(
        &mut self,
        destination: &Destination,
        image: &vendetta_media::Image,
        caption: Option<&str>,
    ) -> Result<()> {
        let mut harness = self.0.lock();
        harness.send_attempts += 1;
        ensure!(
            harness.fail_send_at != Some(harness.send_attempts),
            "lost image receipt"
        );
        if let Some((attempt, retry_after)) = harness.refuse_send_at
            && attempt == harness.send_attempts
        {
            return Err(crate::Refused { retry_after }.into());
        }
        harness.sent_images.push((
            destination.clone(),
            image.bytes().to_vec(),
            caption.map(str::to_owned),
        ));
        Ok(())
    }
    fn answer_callback(&mut self, id: &str, text: &str) -> Result<()> {
        self.0
            .lock()
            .callbacks
            .push((id.to_owned(), text.to_owned()));
        ensure!(!self.0.lock().fail_callback, "Callback acknowledgment lost");
        Ok(())
    }
    fn answer_callback_refusal(&mut self, id: &str, text: &str) -> Result<()> {
        self.0.lock().refusals.push(text.to_owned());
        self.answer_callback(id, text)
    }
    fn is_private_view(&self, id: &str) -> bool {
        self.0.lock().private_callbacks.contains(id)
    }
    fn answer_view(&mut self, id: &str, message: &crate::Rendered) -> Result<()> {
        let mut harness = self.0.lock();
        if let Some(stop) = &harness.stop_after_view {
            stop.store(true, Ordering::Release);
        }
        harness.views.push((id.to_owned(), message.payload.clone()));
        ensure!(!harness.fail_view, "lost private view receipt");
        Ok(())
    }
    fn request_reply(&mut self, destination: &Destination, text: &str) -> Result<String> {
        self.send(
            destination,
            &crate::Rendered {
                payload: json!({"text":text,"force_reply":true}),
            },
        )?;
        Ok(self.0.lock().send_attempts.to_string())
    }
}
