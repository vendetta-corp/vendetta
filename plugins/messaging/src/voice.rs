//! Voice notes and marked sends: transcribing them off the router's thread, the input held behind them, refusals, Retry buttons, and /transcribe.

use super::*;

impl Router {
    pub(super) fn speech_binding_index(&self, binding: &SpeechBinding) -> Option<usize> {
        self.state.topics.iter().position(|topic| {
            topic.conversation_key == binding.conversation_key
                && topic.destination.as_ref() == Some(&binding.destination)
                && topic.final_reference.as_ref() == Some(&binding.reference)
                && !topic.deleted
                && !topic.superseded
                && !topic.closing
                && !self.local_deletions.contains(&binding.conversation_key)
        })
    }

    pub(super) fn queue_speech(&mut self, index: usize, destination: &Destination) -> Result<()> {
        if !crate::owner_chat(self.transport.platform()) || destination.thread.is_none() {
            return self.notice(
                destination,
                "Use /transcribe inside an exact bound Telegram agent topic.",
            );
        }
        if self.speech_job.is_some() {
            return self.notice(destination, "Speech is busy. Wait for the current request to finish; this request was not queued.");
        }
        if self.synthesizer.is_none() {
            return self.notice(
                destination,
                "Subscription speech is not configured. Nothing was generated.",
            );
        }
        let topic = &self.state.topics[index];
        if topic.speech_intent.is_some() {
            return self.notice(destination, "An earlier audio upload is uncertain and will never be replayed. Inspect the conversation and speech delivery state.");
        }
        let Some(reference) = topic.final_reference.clone() else {
            return self.notice(
                destination,
                "No fully confirmed exact OMP/Codex final is available in this topic.",
            );
        };
        let binding = SpeechBinding {
            conversation_key: topic.conversation_key.clone(),
            destination: destination.clone(),
            reference,
        };
        if self.speech_binding_index(&binding).is_none() {
            return self.notice(destination, "This speech target is deleted, superseded, closing, or no longer bound. Nothing was generated.");
        }
        let sender = self.transport.audio_sender()?;
        let mut synthesizer = self.synthesizer.take().expect("checked speech provider");
        let reference = binding.reference.clone();
        let stop = Arc::clone(&self.speech_stop);
        let backend = self.control.clone();
        let worker = std::thread::spawn(move || {
            let result = (|| {
                ensure!(!stop.load(Ordering::Acquire), "Speech cancelled");
                let text = backend.read_final(&reference)?;
                ensure!(
                    !text.trim().is_empty() && text.len() <= 32768,
                    "The complete final exceeds the speech text bound or is empty"
                );
                synthesizer.synthesize(&text, &stop)
            })();
            (synthesizer, sender, result)
        });
        self.speech_job = Some(SpeechJob::Synthesis { binding, worker });
        Ok(())
    }

    pub(super) fn poll_speech(&mut self) -> Result<()> {
        let ready = match &self.speech_job {
            Some(SpeechJob::Synthesis { worker, .. }) => worker.is_finished(),
            Some(SpeechJob::Upload { worker, .. }) => worker.is_finished(),
            None => false,
        };
        if !ready {
            return Ok(());
        }
        match self.speech_job.take().expect("finished speech job") {
            SpeechJob::Synthesis { binding, worker } => {
                let Ok((synthesizer, mut sender, result)) = worker.join() else {
                    return self.notice(
                        &binding.destination,
                        "Speech generation failed. No audio was uploaded.",
                    );
                };
                self.synthesizer = Some(synthesizer);
                let Some(index) = self.speech_binding_index(&binding) else {
                    return Ok(());
                };
                let audio = match result {
                    Ok(audio) => audio,
                    Err(_) => return self.notice(&binding.destination, "Speech generation failed: the exact full final may be unavailable, empty, over 32 KiB, or the subscription service failed. No audio was uploaded."),
                };
                ensure!(
                    self.state.topics[index].speech_intent.is_none(),
                    "Uncertain audio upload is not replayable"
                );
                self.state.topics[index].speech_intent = Some(binding.clone());
                self.save()?;
                self.active()?;
                let destination = binding.destination.clone();
                let stop = Arc::clone(&self.speech_stop);
                let worker = std::thread::spawn(move || {
                    ensure!(!stop.load(Ordering::Acquire), "Speech upload cancelled");
                    sender.send(&destination, &audio)
                });
                self.speech_job = Some(SpeechJob::Upload { binding, worker });
            }
            SpeechJob::Upload { binding, worker } => {
                if matches!(worker.join(), Ok(Ok(())))
                    && let Some(topic) = self.state.topics.iter_mut().find(|topic| {
                        topic.conversation_key == binding.conversation_key
                            && topic.speech_intent.as_ref().is_some_and(|intent| {
                                intent.destination == binding.destination
                                    && intent.reference == binding.reference
                            })
                    })
                {
                    topic.speech_intent = None;
                    self.save()?;
                }
                // Failure retains only the upload intent, without blocking input/finals.
            }
        }
        Ok(())
    }

    /// Polling and draining are bounded. Failed discovery never authorizes closing topics.
    /// The worker's transcription as it answers now: a person's comes and goes
    /// with their link to the admin and the admin's offer. A transcription
    /// already running keeps the service it started with.
    pub(crate) fn offer_worker_transcription(
        &mut self,
        transcriber: Option<Box<dyn muxscope_transcription::Transcriber>>,
    ) {
        if transcriber.is_some() == self.transcriber.is_some() {
            return;
        }
        self.transport.offer_transcription(transcriber.is_some());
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
                "Muxscope is still transcribing {what}, and {} more messages already wait behind it. This one was not sent; send it again once that one went.",
                crate::spoken::MAX_HELD
            );
            self.rejected_input(update, &why)?;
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
                if marked.is_some() {
                    "Voice marks need [transcription] in the Muxscope config. Nothing was sent."
                } else {
                    "Voice transcription is not configured. Set [transcription] in the Muxscope config before sending voice prompts."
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
            let audio = match self.transport.download_voice(&voice) {
                Ok(audio) => audio,
                Err(error) if marked.is_some() => {
                    return self.rejected_input(
                        update,
                        &format!("Could not read {label}: {error}. Nothing was sent."),
                    );
                }
                Err(error) => {
                    eprintln!("Voice download/validation failed; nothing submitted: {error}");
                    return self.refuse_voice(
                        update,
                        &format!("Voice download or audio validation failed: {error}. Nothing was submitted."),
                        (!crate::oversized_voice(&error)).then(|| identity(agent)),
                    );
                }
            };
            // A marked send's voice was measured whole before it was accepted.
            let max_seconds = match kind {
                ClipKind::Mark(_) => muxscope_transcription::MAX_AUDIO_SECONDS,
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
                result = result
                    .and(self.settle_spoken(update, &key, root, agent, initial, &kinds, outcome));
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
            let update = Incoming {
                sequence: receipt.sequence,
                message_id: receipt.message_id,
                authorized: true,
                ..Incoming::new(receipt.destination)
            };
            self.refuse_settled(&update, "Muxscope restarted while it transcribed your message's voice. It was not sent; send it again.")?;
        }
        Ok(())
    }

    /// A settled send is refused as handle_input would: a deleted chat or one
    /// with an uncertain notice gets its outcome and no notice.
    pub(super) fn refuse_settled(&mut self, update: &Incoming, why: &str) -> Result<()> {
        let deleted =
            self.state.topics.iter().any(|topic| {
                topic.deleted && topic.destination.as_ref() == Some(&update.destination)
            });
        if deleted || self.notice_pending(&update.destination) {
            return self.input_outcome(update, InputOutcome::Rejected);
        }
        self.rejected_input(update, why)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn settle_spoken(
        &mut self,
        mut update: Incoming,
        key: &str,
        root: bool,
        agent: (String, String, String),
        initial: Option<Agent>,
        kinds: &[ClipKind],
        outcome: crate::spoken::Outcome,
    ) -> Result<()> {
        let marked = kinds.iter().any(|kind| matches!(kind, ClipKind::Mark(_)));
        let texts = match outcome {
            crate::spoken::Outcome::Failed(why) => {
                return if marked {
                    self.refuse_settled(&update, &why)
                } else {
                    self.refuse_voice(&update, &why, Some(agent))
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
            return self.refuse_settled(&update, "The voice in this marked message is longer than Muxscope transcribes in one send. Nothing was sent: record less, then send it again.");
        }
        // Checked again as before, once the recordings are heard.
        let fresh = self.target(key, root);
        let question = match &fresh {
            Ok(fresh) => {
                fresh.question_pending
                    || self
                        .question_state(fresh)
                        .map_or(true, |inspection| inspection.question.is_some())
            }
            Err(_) => true,
        };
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
            if marked {
                return self.refuse_settled(&update, "Agent changed or started a question while transcribing. The marked message was not sent.");
            }
            // A Retry stays bound to this exact agent, so it is offered only
            // while that agent may still take the note.
            let (why, retry) = match &fresh {
                Err(_) => (
                    "Muxscope could not check the agent once your voice note was transcribed. The voice prompt was not submitted; Retry, or send it again.",
                    true,
                ),
                Ok(_) if !identical => (
                    "The agent changed while your voice note was transcribed. The voice prompt was not submitted; send it again.",
                    false,
                ),
                Ok(fresh) if fresh.state == AgentState::Approval => (
                    "The agent is waiting on an approval. The voice prompt was not submitted; Retry once it is answered.",
                    true,
                ),
                Ok(fresh) if fresh.state == AgentState::Unknown => (
                    "The agent's state could not be read. The voice prompt was not submitted; Retry once it is ready.",
                    true,
                ),
                Ok(_) => (
                    "The agent started a question while your voice note was transcribed. The voice prompt was not submitted; answer the question first.",
                    true,
                ),
            };
            return self.refuse_voice(&update, why, retry.then_some(agent));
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
    pub(super) fn refuse_voice(
        &mut self,
        update: &Incoming,
        why: &str,
        retry: Option<(String, String, String)>,
    ) -> Result<()> {
        let retryable = retry.is_some()
            && matches!(self.transport.platform(), "telegram" | "discord")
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
            return self.refuse_settled(update, why);
        }
        self.input_outcome(update, InputOutcome::Rejected)?;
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
            .transport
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
            self.callback_notice(
                update,
                "This retry has expired. Send or forward the voice note again.",
            );
            let _ = self
                .transport
                .clear_keyboard(&update.destination, &callback.message_id);
            return Ok(());
        };
        // Spent before anything else, so no failure below can press it twice.
        let mut retry = self.voice_retries.remove(index);
        // It goes as new input, in its place among the chat's later input.
        retry.update.sequence = update.sequence;
        self.callback_notice(update, "Fetching and transcribing the voice note again.");
        let _ = self
            .transport
            .clear_keyboard(&retry.destination, &retry.message_id);
        self.handle(&retry.update)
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
        let failure = match self.handle_input(update, initial) {
            Ok(()) => {
                delivery_event(DeliveryEvent::Handled, update, None);
                None
            }
            Err(error) => {
                delivery_event(DeliveryEvent::HandlerFailed, update, Some(&error));
                self.active()?;
                if machines::refused(&error).is_some() {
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
