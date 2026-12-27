//! Voice notes and marked sends: transcribing them off the router's thread, the input held behind them, refusals, and Retry buttons.

use super::*;

pub(super) struct SpokenTarget<'a> {
    pub(super) key: &'a str,
    pub(super) root: bool,
    pub(super) agent: (String, String, String),
    pub(super) initial: Option<Agent>,
    pub(super) kinds: &'a [ClipKind],
}

impl Router {
    /// Polling and draining are bounded. Failed discovery never authorizes closing topics.
    /// The worker's transcription as it answers now: a person's comes and goes
    /// with their link to the admin and the admin's offer. A transcription
    /// already running keeps the service it started with.
    pub(crate) fn offer_worker_transcription(
        &mut self,
        transcriber: Option<Box<dyn vendetta_transcription::Transcriber>>,
    ) {
        if transcriber.is_some() == self.transcriber.is_some() {
            return;
        }
        self.transport
            .unrecorded()
            .offer_transcription(transcriber.is_some());
        self.transcriber = transcriber.map(Arc::from);
    }

    /// Whether the chat has a marked send being transcribed.
    pub(super) fn spoken_pending(&self, destination: &Destination) -> bool {
        self.spoken
            .iter()
            .any(|send| send.update.destination == *destination)
    }

    /// Holds input to a chat whose voice is being transcribed behind it;
    /// true when held. Button presses and the send's own second pass go.
    pub(super) fn hold_behind_spoken(&mut self, update: &Incoming) -> Result<bool> {
        if update.callback.is_some()
            || self.is_stop_command(update)
            || update.heard_voice.is_some()
            || update
                .marks
                .as_ref()
                .is_some_and(|pending| pending.heard.is_some())
        {
            return Ok(false);
        }
        let Some(send) = self
            .spoken
            .iter_mut()
            .find(|send| send.update.destination == update.destination)
        else {
            return Ok(false);
        };
        if send.held.len() >= crate::spoken::MAX_HELD {
            let what = if send
                .kinds
                .iter()
                .any(|kind| matches!(kind, ClipKind::Mark(_)))
            {
                "your marked message"
            } else {
                "your voice note"
            };
            let why = format!(
                "Vendetta is still transcribing {what}, and {} more messages already wait behind it. This one was not sent; send it again once that one went.",
                crate::spoken::MAX_HELD
            );
            self.rejected_input(update, Refusal::VoiceFull, &why)?;
            return Ok(true);
        }
        send.held.push_back(update.clone());
        let key = send.key.clone();
        self.record_held_input(&key, &update.destination, update.sequence)?;
        Ok(true)
    }

    /// Starts transcribing an input's recordings, for `agent`: its voice
    /// note, those it replies to, and a marked send's spoken notes.
    pub(super) fn start_spoken(
        &mut self,
        update: &Incoming,
        key: &str,
        root: bool,
        agent: &Agent,
        initial: Option<&Agent>,
    ) -> Result<()> {
        ensure!(
            !self.spoken_pending(&update.destination),
            "A chat transcribes one send's voice at a time"
        );
        let marked = update.marks.as_ref().filter(|pending| pending.awaiting());
        let Some(transcriber) = self.transcriber.clone() else {
            return self.rejected_input(
                update,
                Refusal::NoTranscriber,
                if marked.is_some() {
                    "Voice marks need [transcription] in the Vendetta config. Nothing was sent."
                } else {
                    "Voice transcription is not configured. Set [transcription] in the Vendetta config before sending voice prompts."
                },
            );
        };
        let subject = if marked.is_some() {
            "marked message"
        } else {
            "voice note"
        };
        let mut recordings = Vec::new();
        if update.heard_voice.is_none() {
            if let Some(voice) = &update.voice {
                recordings.push((ClipKind::Voice, "your voice note".to_owned(), voice.clone()));
            }
            for (number, member) in std::iter::once(update).chain(&update.album).enumerate() {
                if let Some(voice) = &member.reply_voice {
                    recordings.push((
                        ClipKind::Reply(number),
                        "the voice note you replied to".to_owned(),
                        voice.clone(),
                    ));
                }
            }
        }
        for clip in marked
            .map(|pending| pending.clips.as_slice())
            .unwrap_or_default()
        {
            let label = match clip.mark {
                Some(number) => format!("the spoken note of mark {number}"),
                None => "the spoken message".to_owned(),
            };
            recordings.push((ClipKind::Mark(clip.mark), label, clip.voice.clone()));
        }
        let mut kinds = Vec::with_capacity(recordings.len());
        let mut clips = Vec::with_capacity(recordings.len());
        for (kind, label, voice) in recordings {
            self.beat();
            let audio = self.transport.unrecorded().download_voice(&voice);
            if audio.is_err() {
                self.active()?;
            }
            let audio = match audio {
                Ok(audio) => audio,
                Err(error) if marked.is_some() => {
                    return self.rejected_input(
                        update,
                        Refusal::VoiceFailed,
                        &format!("Could not read {label}: {error}. Nothing was sent."),
                    );
                }
                Err(error) => {
                    eprintln!("Voice download/validation failed; nothing submitted: {error}");
                    return self.refuse_voice(
                        update,
                        Refusal::VoiceFailed,
                        &format!("Voice download or audio validation failed: {error}. Nothing was submitted."),
                        (!crate::oversized_voice(&error)).then(|| identity(agent)),
                    );
                }
            };
            // A marked send's voice was measured whole before it was accepted.
            let max_seconds = match kind {
                ClipKind::Mark(_) => vendetta_transcription::MAX_AUDIO_SECONDS,
                ClipKind::Voice | ClipKind::Reply(_) => self.voice_max_seconds,
            };
            kinds.push(kind);
            clips.push(crate::spoken::Clip {
                label,
                audio,
                max_seconds,
            });
        }
        // A send that cannot start is refused; nothing it started keeps running.
        let job = match crate::spoken::Job::start(
            transcriber,
            &self.spoken_places,
            subject,
            clips,
            self.spoken_deadline,
        ) {
            Ok(job) => job,
            Err(_) => {
                return self.refuse_voice(
                    update,
                    Refusal::VoiceFailed,
                    &format!("Could not start transcribing the {subject}'s voice. Nothing was sent; send it again."),
                    marked.is_none().then(|| identity(agent)),
                );
            }
        };
        self.state.spoken.push(SpokenReceipt {
            destination: update.destination.clone(),
            sequence: update.sequence,
            message_id: update.message_id.clone(),
        });
        self.save()?;
        self.spoken.push(SpokenSend {
            job: Some(job),
            kinds,
            update: update.clone(),
            key: key.into(),
            root,
            agent: (
                agent.id.clone(),
                agent.process_key.clone(),
                agent.conversation_key.clone(),
            ),
            initial: initial.cloned(),
            held: std::collections::VecDeque::new(),
        });
        Ok(())
    }

    /// Settles each marked send whose recordings are all heard, failed, or
    /// out of time, then the input that waited behind it.
    pub(super) fn poll_spoken(&mut self) -> Result<()> {
        let started = Instant::now();
        let mut result = Ok(());
        let mut index = 0;
        'sends: while index < self.spoken.len() {
            let outcome = self.spoken[index]
                .job
                .as_mut()
                .and_then(|job| job.poll(Instant::now()));
            if let Some(outcome) = outcome {
                let send = &mut self.spoken[index];
                send.job = None;
                let (update, key, root, agent, initial, kinds) = (
                    send.update.clone(),
                    send.key.clone(),
                    send.root,
                    send.agent.clone(),
                    send.initial.take(),
                    std::mem::take(&mut send.kinds),
                );
                // Saved with the outcome or the claim that follows.
                self.state.spoken.retain(|receipt| {
                    receipt.destination != update.destination || receipt.sequence != update.sequence
                });
                // Stopped meanwhile: it goes to no other, and nor does the rest.
                if self.stopped(&agent.1) {
                    self.spoken[index].held.push_front(update);
                    result = result.and(self.end_waiting(&key));
                    continue;
                }
                result = result.and(self.settle_spoken(
                    update,
                    SpokenTarget {
                        key: &key,
                        root,
                        agent,
                        initial,
                        kinds: &kinds,
                    },
                    outcome,
                ));
            }
            // Stopped since the tick began: what waits for it does not go.
            if self.spoken[index].job.is_none() && !self.spoken[index].held.is_empty() {
                let key = self.spoken[index].key.clone();
                result = result.and(self.end_waiting(&key));
                if !self.spoken.get(index).is_some_and(|send| send.key == key) {
                    continue;
                }
            }
            // The input that waited behind a settled send goes in order, whatever
            // became of it: at least one a tick, more while the tick has time.
            let mut went = 0;
            while self.spoken[index].job.is_none()
                && (went == 0 || started.elapsed() < self.spoken_flush_budget)
            {
                let Some(update) = self.spoken[index].held.pop_front() else {
                    break;
                };
                went += 1;
                // Out of the list while it goes, so it is not held behind itself.
                let send = self.spoken.remove(index);
                self.release_held_input(&send.key, update.sequence);
                result = result.and(self.dispatch_collected_input(&update));
                // A new spoken send in the chat: the rest waits behind it.
                if let Some(next) = self
                    .spoken
                    .iter_mut()
                    .find(|next| next.update.destination == send.update.destination)
                {
                    for held in send.held.into_iter().rev() {
                        next.held.push_front(held);
                    }
                    continue 'sends;
                }
                self.spoken.insert(index, send);
            }
            if self.spoken[index].job.is_none() && self.spoken[index].held.is_empty() {
                self.spoken.remove(index);
            } else {
                index += 1;
            }
        }
        result
    }

    /// Marked sends a restart interrupted while they were transcribed: not
    /// sent, and the owner is told so.
    pub(super) fn recover_spoken(&mut self) -> Result<()> {
        while let Some(index) = self.state.spoken.iter().position(|receipt| {
            !self.spoken.iter().any(|send| {
                send.update.destination == receipt.destination
                    && send.update.sequence == receipt.sequence
            })
        }) {
            let receipt = self.state.spoken.remove(index);
            self.recovered.push(receipt.destination.clone());
            let update = Incoming {
                sequence: receipt.sequence,
                message_id: receipt.message_id,
                authorized: true,
                ..Incoming::new(receipt.destination)
            };
            self.refuse_settled(&update, Refusal::Restarted, "Vendetta restarted while it transcribed your message's voice. It was not sent; send it again.")?;
        }
        Ok(())
    }

    /// A settled send is refused as handle_input would: a deleted chat or one
    /// with an uncertain notice gets its outcome and no notice.
    #[track_caller]
    pub(super) fn refuse_settled(
        &mut self,
        update: &Incoming,
        reason: Refusal,
        why: &str,
    ) -> Result<()> {
        let deleted =
            self.state.topics.iter().any(|topic| {
                topic.deleted && topic.destination.as_ref() == Some(&update.destination)
            });
        if deleted || self.notice_pending(&update.destination) {
            return self.refuse_input(update, reason);
        }
        self.rejected_input(update, reason, why)
    }

    pub(super) fn settle_spoken(
        &mut self,
        mut update: Incoming,
        target: SpokenTarget<'_>,
        outcome: crate::spoken::Outcome,
    ) -> Result<()> {
        let SpokenTarget {
            key,
            root,
            mut agent,
            initial,
            kinds,
        } = target;
        let marked = kinds.iter().any(|kind| matches!(kind, ClipKind::Mark(_)));
        let texts = match outcome {
            crate::spoken::Outcome::Failed(why) => {
                return if marked {
                    self.refuse_settled(&update, Refusal::VoiceFailed, &why)
                } else {
                    self.refuse_voice(&update, Refusal::VoiceFailed, &why, Some(agent))
                };
            }
            crate::spoken::Outcome::Heard(texts) => texts,
        };
        // A marked send is never cut: a mark would lose its note.
        if kinds
            .iter()
            .zip(&texts)
            .any(|(kind, said)| matches!(kind, ClipKind::Mark(_)) && said.cut)
        {
            return self.refuse_settled(&update, Refusal::VoiceTooLong, "The voice in this marked message is longer than Vendetta transcribes in one send. Nothing was sent: record less, then send it again.");
        }
        // Checked again as before, once the recordings are heard.
        let fresh = self.target(key, root);
        if fresh.as_ref().is_err_and(|error| self.unlisted(error)) {
            return self.hold_unlisted(&update);
        }
        // Restarted meanwhile, its conversation goes on in the new process; or
        // the same one is listed from another worker's side now.
        if let Ok(fresh) = &fresh
            && fresh.process_key != agent.1
            && (fresh.process_key == agent.1 || self.ended_by_restart(&agent.1))
        {
            agent = identity(fresh);
        }
        // A restart is ending the agent, or brings the new one, or failed to: it
        // waits as it came, to be transcribed again once it goes.
        let index = self
            .state
            .topics
            .iter()
            .position(|topic| topic.conversation_key == key && !topic.deleted);
        if let Some(index) = index
            && self.holds_behind_approval(index, &update)
            && match &fresh {
                Ok(fresh) => fresh.process_key == agent.1 && waiting::stopping(fresh),
                Err(_) => self.restarting(index) || self.restores_exited(key, &agent.1, &update),
            }
        {
            return self.hold_for_exit(&update, key, &agent.1);
        }
        // `None` when it cannot be told.
        let asks = match &fresh {
            Ok(fresh) if fresh.question_pending => Some(true),
            Ok(fresh) => self.question_state(fresh).ok().map(|inspection| {
                inspection.question.is_some() && !self.goes_past_card(fresh, &update)
            }),
            Err(_) => None,
        };
        let question = asks != Some(false);
        // Changed is identity alone; the same agent in another state is not ready.
        let identical = fresh.as_ref().is_ok_and(|fresh| {
            fresh.id == agent.0 && fresh.process_key == agent.1 && fresh.conversation_key == agent.2
        });
        let ready = identical
            && fresh.as_ref().is_ok_and(|fresh| {
                matches!(
                    fresh.state,
                    AgentState::Idle | AgentState::Input | AgentState::Running
                )
            });
        if !ready || question {
            // It waits as it came, to be transcribed again once it goes.
            if identical
                && asks != Some(true)
                && let Ok(fresh) = &fresh
                && let Some(index) = index
                && (self.hold_behind_state(index, &update, fresh)?
                    || (ready
                        && self.hold_passing(index, &update, fresh, waiting::Block::Unread)?))
            {
                return Ok(());
            }
            if marked && identical && asks != Some(true) {
                return self.refuse_settled(&update, Refusal::NotReady, "The agent could not take the marked message this moment. It was not sent; send it again shortly.");
            }
            if marked {
                return self.refuse_settled(&update, Refusal::AgentChanged, "Agent changed or started a question while transcribing. The marked message was not sent.");
            }
            // A Retry stays bound to this exact agent, so it is offered only
            // while that agent may still take the note.
            let (reason, why, retry) = match fresh
                .as_ref()
                .ok()
                .filter(|_| !ready || asks.is_some())
            {
                None => (
                    Refusal::Preflight,
                    "Vendetta could not check the agent once your voice note was transcribed. The voice prompt was not submitted; Retry, or send it again.",
                    true,
                ),
                Some(_) if !identical => (
                    Refusal::AgentChanged,
                    "The agent changed while your voice note was transcribed. The voice prompt was not submitted; send it again.",
                    false,
                ),
                Some(fresh) if fresh.state == AgentState::Approval => (
                    Refusal::Approval,
                    "The agent is waiting on an approval. The voice prompt was not submitted; Retry once it is answered.",
                    true,
                ),
                Some(fresh) if fresh.state == AgentState::Unknown => (
                    Refusal::UnknownState,
                    "The agent's state could not be read. The voice prompt was not submitted; Retry once it is ready.",
                    true,
                ),
                Some(_) => (
                    Refusal::QuestionOpen,
                    "The agent started a question while your voice note was transcribed. The voice prompt was not submitted; answer the question first.",
                    true,
                ),
            };
            return self.refuse_voice(&update, reason, why, retry.then_some(agent));
        }
        let mut heard = crate::marks::Heard {
            said: None,
            notes: Default::default(),
            agent: agent.clone(),
        };
        let mut voice = crate::HeardVoice {
            agent,
            voice: None,
            replies: Vec::new(),
        };
        for (kind, said) in kinds.iter().zip(texts) {
            match *kind {
                ClipKind::Mark(Some(mark)) => {
                    heard.notes.insert(mark, said.text);
                }
                // Trimmed once, so its history copy reads it back exactly.
                ClipKind::Mark(None) => heard.said = Some(said.text.trim().to_owned()),
                ClipKind::Voice => voice.voice = Some(said),
                ClipKind::Reply(number) => voice.replies.push((number, said)),
            }
        }
        if marked {
            update
                .marks
                .as_mut()
                .context("A marked send lost its marks")?
                .heard = Some(heard);
        }
        if kinds
            .iter()
            .any(|kind| matches!(kind, ClipKind::Voice | ClipKind::Reply(_)))
        {
            update.heard_voice = Some(voice);
        }
        self.send_heard(&update, initial.as_ref())
    }

    /// Refuses a voice note before anything was submitted. `retry`: what
    /// failed may go another time, so Telegram and Discord offer the owner
    /// Retry, which fetches the voice again; the app has its own Send again.
    /// `retry`: the agent the voice was for, when Retry may fetch it again.
    #[track_caller]
    pub(super) fn refuse_voice(
        &mut self,
        update: &Incoming,
        reason: Refusal,
        why: &str,
        retry: Option<(String, String, String)>,
    ) -> Result<()> {
        let retryable = retry.is_some()
            && self.transport.capabilities().retries_voice
            && update.marks.is_none()
            && (update.voice.is_some()
                || std::iter::once(update)
                    .chain(&update.album)
                    .any(|member| member.reply_voice.is_some()));
        let deleted =
            self.state.topics.iter().any(|topic| {
                topic.deleted && topic.destination.as_ref() == Some(&update.destination)
            });
        if !retryable || deleted || self.notice_pending(&update.destination) {
            return self.refuse_settled(update, reason, why);
        }
        self.refuse_input(update, reason)?;
        let token = format!(
            "vr:{:016x}",
            std::hash::BuildHasher::hash_one(
                &std::collections::hash_map::RandomState::new(),
                update.sequence
            )
        );
        let mut parts = self.transport.render(
            &format!("{why} Retry fetches and transcribes it again, within the hour."),
            Format::Plain,
        )?;
        ensure!(parts.len() == 1, "Invalid voice retry rendering");
        parts[0].payload["reply_markup"] =
            json!({"inline_keyboard": [[{"text": "Retry", "callback_data": token}]]});
        // An uncertain send is never repeated, and offers nothing to press.
        self.active()?;
        self.state.notices.push(NoticeIntent {
            destination: update.destination.clone(),
            chunk: 0,
        });
        self.save()?;
        self.active()?;
        let message_id = self
            .delivery()?
            .send_tracked(&update.destination, &parts[0])
            .map_err(|_| {
                anyhow::anyhow!("Messaging notice outcome is uncertain; it will not be replayed")
            })?;
        self.state.notices.pop();
        self.save()?;
        let now = Instant::now();
        self.voice_retries.retain(|retry| retry.expires > now);
        if self.voice_retries.len() >= MAX_VOICE_RETRIES {
            self.voice_retries.remove(0);
        }
        let mut update = update.clone();
        update.heard_voice = None;
        update.expected_agent = retry;
        self.voice_retries.push(VoiceRetry {
            token,
            destination: update.destination.clone(),
            message_id,
            update,
            expires: now + VOICE_RETRY_LIFETIME,
        });
        Ok(())
    }

    /// The owner pressed Retry on a voice failure: once, for that exact
    /// notice and chat, the input goes again as it came, voice fetched anew.
    pub(super) fn voice_retry_callback(&mut self, update: &Incoming) -> Result<()> {
        let callback = update.callback.as_ref().context("Missing retry callback")?;
        let now = Instant::now();
        self.voice_retries.retain(|retry| retry.expires > now);
        let Some(index) = self.voice_retries.iter().position(|retry| {
            update.authorized
                && retry.destination == update.destination
                && retry.message_id == callback.message_id
                && retry.token == callback.data
        }) else {
            self.callback_refusal(
                update,
                "This retry has expired. Send or forward the voice note again.",
            );
            let _ = self
                .effect()?
                .clear_keyboard(&update.destination, &callback.message_id);
            return Ok(());
        };
        // Spent before anything else, so no failure below can press it twice.
        let mut retry = self.voice_retries.remove(index);
        // It goes as new input, in its place among the chat's later input.
        retry.update.sequence = update.sequence;
        self.callback_notice(update, "Fetching and transcribing the voice note again.");
        let _ = self
            .effect()?
            .clear_keyboard(&retry.destination, &retry.message_id);
        match self.handle(&retry.update) {
            Err(error) if unlisted::untaken(&error) => self.hold_unlisted(&retry.update),
            handled => handled,
        }
    }

    /// A marked send's second pass, as its first came: from a held prompt
    /// with that prompt's agent, else as any input.
    pub(super) fn send_heard(&mut self, update: &Incoming, initial: Option<&Agent>) -> Result<()> {
        self.state.update = Some(UpdateClaim {
            sequence: update.sequence,
            destination: update.destination.clone(),
        });
        self.save()?;
        // Settled as the main loop settles a failed update, and reported to it.
        let mut handled = self.handle_input(update, initial);
        if handled.as_ref().is_err_and(unlisted::untaken) {
            handled = self.hold_unlisted(update);
        }
        let failure = match handled {
            Ok(()) => {
                delivery_event(DeliveryEvent::Handled, update, None);
                None
            }
            Err(error) => {
                delivery_event(DeliveryEvent::HandlerFailed, update, Some(&error));
                self.active()?;
                if sandboxes::refused(&error).is_some() {
                    self.release_refused(update, &error)?;
                    None
                } else {
                    if !self.notice_pending(&update.destination)
                        && !self.state.topics.iter().any(|topic| {
                            topic.deleted && topic.destination.as_ref() == Some(&update.destination)
                        })
                    {
                        let _ = self.notice(&update.destination, "This message could not be completed and will not be replayed. If its input was attempted, its outcome may be uncertain. Inspect the agent terminal before retrying.");
                    }
                    Some(error)
                }
            }
        };
        self.active()?;
        self.state.update = None;
        self.save()?;
        failure.map_or(Ok(()), Err)
    }
}
