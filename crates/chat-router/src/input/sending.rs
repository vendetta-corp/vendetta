//! Off-thread `send_message` dispatch, per-chat hold queue, and receipt settlement.

use super::super::*;
use super::{InFlightSend, Sent};
use crate::app_wire::Receipt;
use crate::backend::Prompt;
use vendetta_protocol::rpc::conversation::GivenRow;

pub(super) struct SendTarget<'a> {
    pub(super) update: &'a Incoming,
    pub(super) key: &'a str,
    pub(super) current: &'a Agent,
}

pub(super) struct SentMessage {
    pub(super) images_empty: bool,
    pub(super) voice_transcript: Option<String>,
    pub(super) cut: Vec<(&'static str, Option<u32>, u32)>,
}

impl Router {
    pub(in super::super) fn sending_pending(&self, destination: &Destination) -> bool {
        self.sending
            .iter()
            .any(|send| send.update.destination == *destination)
    }

    pub(in super::super) fn sending_pending_sequence(&self, sequence: i64) -> bool {
        self.sending
            .iter()
            .any(|send| send.update.sequence == sequence)
    }

    /// Whether the update `sequence` is being sent or transcribed off the
    /// router's thread, or waits behind one that is.
    pub(in super::super) fn in_flight(&self, sequence: i64) -> bool {
        let sending = self.sending.iter().map(|send| (&send.update, &send.held));
        let spoken = self.spoken.iter().map(|send| (&send.update, &send.held));
        sending.chain(spoken).any(|(update, held)| {
            update.sequence == sequence || held.iter().any(|held| held.sequence == sequence)
        })
    }

    pub(in super::super) fn is_stop_command(&self, update: &Incoming) -> bool {
        update.callback.is_none()
            && update.voice.is_none()
            && matches!(
                commands::parse(
                    update.text.as_deref().unwrap_or_default(),
                    self.transport.bot_username(),
                ),
                commands::Parsed::Slash {
                    local: Some("stop"),
                    ..
                }
            )
    }

    /// Holds non-callback input (other than `/stop`) to a chat whose previous
    /// `send_message` is still running off the router thread, preserving
    /// per-chat order while letting the owner's `/stop` win immediately.
    pub(in super::super) fn hold_behind_sending(&mut self, update: &Incoming) -> Result<bool> {
        if update.callback.is_some() || self.is_stop_command(update) {
            return Ok(false);
        }
        let Some(index) = self.sending_ahead(&update.destination)? else {
            return Ok(false);
        };
        let send = &mut self.sending[index];
        if send.held.len() >= crate::spoken::MAX_HELD {
            let why = format!(
                "Vendetta is still confirming your previous message, and {} more messages already wait behind it. This one was not sent; send it again once that one settles.",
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

    /// Settles every off-thread `send_message` whose reply has arrived, then
    /// dispatches any inputs that waited behind it in order.
    pub(in super::super) fn poll_sending(&mut self) -> Result<()> {
        let started = Instant::now();
        let mut result = Ok(());
        let mut index = 0;
        'sends: while index < self.sending.len() {
            let outcome = match self.sending[index].receiver.as_mut() {
                Some(rx) => match rx.try_recv() {
                    // Whatever came of it, a cancelled one is not sent again.
                    Ok(sent) if self.sending[index].cancel => self.after_cancel(index, sent)?,
                    Ok(sent) => {
                        self.sending[index].why = sent.standing.why();
                        let request = self.sending[index].update.request.as_deref();
                        let key = &self.sending[index].key;
                        let standing = request.and_then(|request| sent.standing.of(key, request));
                        self.answer_of(index, Self::map_control_result(sent.result), standing)?
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        let ended = Self::map_control_result(Err(anyhow::anyhow!(
                            "Background send_message thread ended without a reply"
                        )));
                        match self.sending[index].cancel {
                            true => Some(ended),
                            false => self.answer_of(index, ended, None)?,
                        }
                    }
                },
                None => None,
            };
            if let Some(receipt) = outcome {
                let send = &mut self.sending[index];
                send.receiver = None;
                let (update, key, agent, images_empty, voice_transcript, cut) = (
                    send.update.clone(),
                    send.key.clone(),
                    send.agent.clone(),
                    send.images_empty,
                    send.voice_transcript.take(),
                    std::mem::take(&mut send.cut),
                );
                result = result.and(self.finish_send_message(
                    SendTarget {
                        update: &update,
                        key: &key,
                        current: &agent,
                    },
                    SentMessage {
                        images_empty,
                        voice_transcript,
                        cut,
                    },
                    receipt,
                ));
            }
            // Stopped since the tick began: what waits for it does not go.
            if self.sending[index].receiver.is_none() && !self.sending[index].held.is_empty() {
                let key = self.sending[index].key.clone();
                result = result.and(self.end_waiting(&key));
            }
            let mut went = 0;
            while self.sending[index].receiver.is_none()
                && (went == 0 || started.elapsed() < self.spoken_flush_budget)
            {
                let Some(update) = self.sending[index].held.pop_front() else {
                    break;
                };
                went += 1;
                let send = self.sending.remove(index);
                self.release_held_input(&send.key, update.sequence);
                result = result.and(self.dispatch_collected_input(&update));
                // Never behind one to an agent stopped since.
                let ahead = self.sending_ahead(&send.update.destination);
                let ahead = ahead.unwrap_or_else(|error| {
                    result = std::mem::replace(&mut result, Ok(())).and(Err(error));
                    None
                });
                if let Some(next) = ahead {
                    for held in send.held.into_iter().rev() {
                        self.sending[next].held.push_front(held);
                    }
                    continue 'sends;
                }
                self.sending.insert(index, send);
            }
            if self.sending[index].receiver.is_none() && self.sending[index].held.is_empty() {
                self.sending.remove(index);
            } else {
                index += 1;
            }
        }
        result
    }

    /// What came of the send at `index`, tried in vain: of one its worker saves, how it stands
    /// there, or none while it is sent again under the same request.
    fn answer_of(
        &mut self,
        index: usize,
        outcome: Result<Value>,
        standing: Option<Option<Value>>,
    ) -> Result<Option<Result<Value>>> {
        let send = &self.sending[index];
        let (Err(error), Some(prompt), Some(request)) =
            (&outcome, send.again.clone(), send.update.request.clone())
        else {
            return Ok(Some(outcome));
        };
        let (key, agent) = (send.key.clone(), send.agent.clone());
        let over = send.dropped || sandboxes::refused(error).is_some() || self.gone_for_good(&key);
        match standing {
            Some(Some(listed)) => {
                return Ok(Some(Ok(json!({
                    "id": agent.id, "submitted": true, "prompt": listed["prompt"],
                    "delivery": listed["delivery"], "reason": listed["why"],
                    "row": GivenRow { source: request, ts_ms: 0 },
                }))));
            }
            // Its worker answers, and did not take it at two tries.
            Some(None) if self.sending[index].missed > 0 => return Ok(Some(outcome)),
            Some(None) => self.sending[index].missed += 1,
            None => {}
        }
        // A stop before it was sent says nothing of it.
        if over || !prompt.ended && self.stopped(&agent.process_key) {
            return Ok(Some(outcome));
        }
        let rx = self.spawn_send(&agent, prompt, true)?;
        let send = &mut self.sending[index];
        send.receiver = Some(rx);
        let why = send.why;
        // Those behind it wait for the same.
        let waits: Vec<_> = std::iter::once(&send.update)
            .chain(&send.held)
            .filter_map(|update| Some((update.destination.clone(), update.message_id.clone()?)))
            .collect();
        for (destination, message) in waits {
            self.show_away(&destination, &message, why)?;
        }
        Ok(None)
    }

    /// Sends `prompt` to the worker of `agent` off this thread, `tried` if it went
    /// before, and asks how it stands there if nothing came of it.
    fn spawn_send(
        &mut self,
        agent: &Agent,
        prompt: Prompt,
        tried: bool,
    ) -> Result<std::sync::mpsc::Receiver<Sent>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let control = self.control.clone();
        let inbox = self.observed.inbox().cloned();
        let agent = agent.clone();
        let send_timeout = self.send_timeout;
        vendetta_instance::Builder::new()
            .name("send-message".into())
            .spawn(move || {
                let result = control.send_message(
                    &agent.id,
                    &agent.conversation_key,
                    &agent.process_key,
                    &prompt,
                    (send_timeout, tried),
                );
                let standing = match (&result, &prompt.request) {
                    (Err(_), Some(request)) => {
                        control.standing(&agent.conversation_key, std::slice::from_ref(request))
                    }
                    _ => Default::default(),
                };
                let _ = tx.send(Sent {
                    result,
                    standing,
                    back: None,
                });
                if let Some(inbox) = inbox {
                    inbox.notify();
                }
            })?;
        Ok(rx)
    }

    /// Takes the message on its way off this thread back, if it is one its worker saves; false for
    /// any other.
    pub(in super::super) fn cancel_sending(
        &mut self,
        destination: &Destination,
        message: &str,
    ) -> Result<bool> {
        let send = self.sending.iter_mut().find(|send| {
            send.receiver.is_some()
                && send.again.is_some()
                && send.update.destination == *destination
                && send.update.message_id.as_deref() == Some(message)
        });
        let Some(send) = send else {
            return Ok(false);
        };
        send.cancel = true;
        let sequence = send.update.sequence;
        self.owe_cancel(sequence, true)?;
        Ok(true)
    }

    /// What came of the cancelled send at `index`: none while its worker is still asked, or once it
    /// is settled as cancelled.
    fn after_cancel(&mut self, index: usize, sent: Sent) -> Result<Option<Result<Value>>> {
        let send = &self.sending[index];
        let (update, key, agent) = (send.update.clone(), send.key.clone(), send.agent.clone());
        match sent.back {
            Some(Ok(())) => {}
            // An older worker, which may have given it: sent again it could run.
            Some(Err(why)) if why == "unknown" => {
                return Ok(Some(Self::map_control_result(sent.result)));
            }
            Some(Err(why)) => {
                // Asked for again, it is told as it stands.
                self.sending[index].cancel = false;
                self.sending[index].missed = 0;
                self.owe_cancel(update.sequence, false)?;
                self.notice(&update.destination, receipts::not_withdrawn(&why))?;
                let prompt = self.sending[index].again.clone().unwrap_or_default();
                let rx = self.spawn_send(&agent, prompt, true)?;
                self.sending[index].receiver = Some(rx);
                return Ok(None);
            }
            // Its worker answers, and twice could not take it back: nobody can say.
            None if send.dropped
                || self.gone_for_good(&key)
                || sent.standing.is_answered() && send.missed > 1 =>
            {
                return Ok(Some(Self::map_control_result(sent.result)));
            }
            None => {
                let send = &mut self.sending[index];
                send.missed = match sent.standing.is_answered() {
                    true => send.missed + 1,
                    false => 0,
                };
                let why = sent.standing.why();
                let (tx, rx) = std::sync::mpsc::channel();
                let (control, limit) = (self.control.clone(), self.send_timeout);
                let inbox = self.observed.inbox().cloned();
                let request = update.request.clone().unwrap_or_default();
                vendetta_instance::Builder::new()
                    .name("take-back".into())
                    .spawn(move || {
                        let end = Instant::now() + limit;
                        let mut back = control.take_back(&key, &request);
                        while back.is_none() && Instant::now() < end {
                            std::thread::sleep(Duration::from_millis(500).min(limit));
                            back = control.take_back(&key, &request);
                        }
                        let standing = match &back {
                            None => control.standing(&key, std::slice::from_ref(&request)),
                            Some(_) => Default::default(),
                        };
                        let _ = tx.send(Sent {
                            result: Err(anyhow::anyhow!("Its worker did not answer")),
                            standing,
                            back,
                        });
                        if let Some(inbox) = inbox {
                            inbox.notify();
                        }
                    })?;
                self.sending[index].receiver = Some(rx);
                if let Some(message) = &update.message_id {
                    self.show_away(&update.destination, message, why)?;
                }
                return Ok(None);
            }
        }
        self.sending[index].receiver = None;
        self.clear_pending_input(&key, update.sequence);
        self.disown(update.sequence);
        self.save()?;
        if let Some(message) = &update.message_id {
            self.end_held(&update.destination, message, Some(Receipt::Cancelled));
        }
        Ok(None)
    }

    /// Whether nothing will answer for the conversation `key` any more: its computer was removed, or
    /// its chat deleted.
    fn gone_for_good(&self, key: &str) -> bool {
        let mut topics = self.state.topics.iter();
        self.chats.deleted.contains(key)
            || topics.any(|topic| topic.conversation_key == key && topic.deleted)
    }

    fn send_wait(&mut self, agent: &Agent) -> Duration {
        #[cfg(not(any(test, feature = "testing")))]
        if self.has(agent.provider.as_str(), Capability::ScreenPrompts) {
            return Duration::ZERO;
        }
        let _ = agent;
        self.send_inline_wait
    }

    fn map_control_result(result: Result<Value>) -> Result<Value> {
        result.map_err(
            |error| match sandboxes::SandboxRefused::from_error(&error) {
                Some(refused) => refused.into(),
                None => delivery_diagnostics::ControlFailure::new(&error).into(),
            },
        )
    }

    /// The id `update` is saved under where the worker of `agent` does that;
    /// none for one that is sent as any other.
    pub(super) fn request_of<'a>(update: &'a Incoming, agent: &Agent) -> Option<&'a str> {
        let request = update.request.as_deref()?;
        let words = || {
            !std::iter::once(update)
                .chain(&update.album)
                .any(Incoming::has_file)
        };
        // Files reach a sandbox as bytes with the call, which nothing keeps.
        (agent.saves_messages
            && (agent.sandbox.is_none() || words())
            && (agent.saves_voice || !hearing::has_unheard(update)))
        .then_some(request)
    }

    /// Whether `update` goes to the worker of `agent` whatever that agent does,
    /// and waits there, saved: a message of words, voice, photos and files that nothing
    /// sent before it waits here ahead of. An album is one, by its first member.
    pub(in super::super) fn goes_saved(&self, update: &Incoming, agent: &Agent) -> bool {
        Self::request_of(update, agent).is_some() && self.savable(update, &agent.conversation_key)
    }

    /// Whether `update`, the first that waits here for `agent`, goes to its worker instead.
    pub(in super::super) fn saved_from_here(&self, update: &Incoming, agent: &Agent) -> bool {
        Self::request_of(update, agent).is_some()
            && self.keepable(update)
            && !super::super::asking::is_command(update)
    }

    /// Whether `update` may be saved for the conversation `key`, if its worker does that.
    pub(in super::super) fn savable(&self, update: &Incoming, key: &str) -> bool {
        self.keepable(update)
            && !self.held_prompts.contains_key(key)
            && !self.held_stops.contains_key(key)
    }

    fn keepable(&self, update: &Incoming) -> bool {
        update.request.is_some()
            && update.callback.is_none()
            && update.reply_to.is_none()
            // A chat service's recordings are not kept: their words come first.
            && !(self.transport.capabilities().gives_again && hearing::has_unheard(update))
    }

    /// `own` when its worker saves it under its id.
    pub(super) fn dispatch_send_message(
        &mut self,
        (update, own): (&Incoming, bool),
        key: &str,
        current: &Agent,
        (words, files): (crate::places::Words, Vec<String>),
        voice_transcript: Option<String>,
        cut: Vec<(&'static str, Option<u32>, u32)>,
    ) -> Result<()> {
        let own = own.then(|| update.request.clone()).flatten();
        if own.is_none() && !self.has(current.provider.as_str(), Capability::ScreenPrompts) {
            let receipt = self.call(
                "send_message",
                json!({"id": current.id, "text": words.text, "request": update.request}),
            );
            return self.finish_send_message(
                SendTarget {
                    update,
                    key,
                    current,
                },
                SentMessage {
                    images_empty: true,
                    voice_transcript,
                    cut,
                },
                receipt,
            );
        }
        self.active()?;
        self.commit_durable()?;
        self.keep_recordings(update, &words.places);
        let prompt = Prompt {
            text: words.text,
            recordings: words.places,
            request: own,
            files,
            ended: waiting::stopping(current),
        };
        let rx = self.spawn_send(current, prompt.clone(), false)?;
        let wait = self.send_wait(current);
        let again = prompt.request.is_some().then_some(prompt);
        let answered = match rx.recv_timeout(wait) {
            // Its worker says how it stands (`answer_of`).
            Ok(sent) if sent.result.is_err() && again.is_some() => {
                let (tx, rx) = std::sync::mpsc::channel();
                let _ = tx.send(sent);
                Err((std::sync::mpsc::RecvTimeoutError::Timeout, rx))
            }
            Ok(sent) => Ok(sent.result),
            Err(error) => Err((error, rx)),
        };
        match answered {
            Ok(result) => self.finish_send_message(
                SendTarget {
                    update,
                    key,
                    current,
                },
                SentMessage {
                    images_empty: true,
                    voice_transcript,
                    cut,
                },
                Self::map_control_result(result),
            ),
            Err((std::sync::mpsc::RecvTimeoutError::Timeout, rx)) => {
                self.sending.push(InFlightSend {
                    update: update.clone(),
                    key: key.to_owned(),
                    agent: current.clone(),
                    images_empty: true,
                    voice_transcript,
                    cut,
                    receiver: Some(rx),
                    held: std::collections::VecDeque::new(),
                    again,
                    missed: 0,
                    why: receipts::AWAY,
                    cancel: false,
                    dropped: false,
                });
                Ok(())
            }
            Err((std::sync::mpsc::RecvTimeoutError::Disconnected, _)) => self.finish_send_message(
                SendTarget {
                    update,
                    key,
                    current,
                },
                SentMessage {
                    images_empty: true,
                    voice_transcript,
                    cut,
                },
                Self::map_control_result(Err(anyhow::anyhow!(
                    "Background send_message thread ended without a reply"
                ))),
            ),
        }
    }

    /// Says which row of the message log the owner's message becomes, before its agent gets it. Only
    /// one of a harness that `names_messages` is there then; a command is no message there, unless
    /// it is `saved`.
    pub(super) fn name_row(&mut self, update: &Incoming, agent: &Agent, prompt: &str, saved: bool) {
        if let Some(request) = &update.request
            && self.has(agent.provider.as_str(), Capability::NamesMessages)
            && (saved || !prompt.trim_start().starts_with('/'))
        {
            let source = if saved {
                request.clone()
            } else {
                vendetta_protocol::given_source(request)
            };
            self.show_row(update, Some(&GivenRow { source, ts_ms: 0 }));
        }
    }

    /// The row the send's answer names, or none where the log took no message it got.
    fn row_named(&mut self, update: &Incoming, receipt: &Value) {
        let row: Option<GivenRow> =
            serde_json::from_value(receipt["row"].clone()).unwrap_or_default();
        if row.is_some() || receipt["submitted"] == true {
            self.show_row(update, row.as_ref());
        }
    }

    fn show_row(&mut self, update: &Incoming, row: Option<&GivenRow>) {
        if !self.commit_or_skip() {
            return;
        }
        for member in std::iter::once(update).chain(&update.album) {
            if let Some(message) = &member.message_id {
                let transport = self.transport.unrecorded();
                let _ = transport.input_row(&update.destination, message, row);
            }
        }
    }

    fn clear_pending_input(&mut self, key: &str, sequence: i64) {
        if let Some(topic) = self
            .state
            .topics
            .iter_mut()
            .find(|topic| topic.conversation_key == key)
            && matches!(topic.pending, Some(Pending::Input { sequence: pending }) if pending == sequence)
        {
            topic.pending = None;
        }
    }

    pub(super) fn finish_send_message(
        &mut self,
        target: SendTarget<'_>,
        message: SentMessage,
        receipt: Result<Value>,
    ) -> Result<()> {
        let SendTarget {
            update,
            key,
            current,
        } = target;
        let SentMessage {
            images_empty,
            voice_transcript,
            cut,
        } = message;
        let index = self
            .state
            .topics
            .iter()
            .position(|topic| topic.conversation_key == key);
        let deleted = index.is_some_and(|i| self.state.topics[i].deleted);
        if let Ok(receipt) = &receipt {
            self.row_named(update, receipt);
        }
        // Not one that a stop took back meanwhile.
        let goes = index.is_some_and(|i| {
            matches!(self.state.topics[i].pending,
                Some(Pending::Input { sequence }) if sequence == update.sequence)
        });
        if let Err(error) = &receipt
            && goes
            && !deleted
            && self.hold_not_yet(update, error)?
        {
            return Ok(());
        }
        // A sandbox refusal reached nothing: the prompt is rejected, never
        // uncertain, and the topic stays open for the next one.
        let receipt = match receipt {
            Err(error) if sandboxes::refused(&error).is_some() => {
                self.clear_pending_input(key, update.sequence);
                self.refuse_input(update, Refusal::SandboxRefused)?;
                if deleted {
                    return Ok(());
                }
                return self.notice(
                    &update.destination,
                    &format!("Nothing was submitted. {error}"),
                );
            }
            // Sent, but not confirmed: marked on its message, never resent,
            // and the chat takes the next one at once.
            Err(error) => {
                self.active()?;
                if !self.release_unconfirmed(update, &error)? {
                    // A stop took its fence meanwhile: its message still says so.
                    self.settle_unconfirmed(update, &error, deleted)?;
                }
                return Ok(());
            }
            Ok(receipt) => receipt,
        };
        if receipt["id"] == current.id
            && receipt["submitted"] == false
            && receipt["rejected"] == true
        {
            self.clear_pending_input(key, update.sequence);
            let given = serde_json::from_value::<Option<vendetta_protocol::InputBlockReason>>(
                receipt["reason"].clone(),
            )
            .unwrap_or(Some(vendetta_protocol::InputBlockReason::Unavailable));
            let reason = given.unwrap_or(vendetta_protocol::InputBlockReason::Unavailable);
            // Something holds its terminal: its card, the message behind it. An
            // approval its state does not tell of is seen there alone too.
            let unsaid = reason == vendetta_protocol::InputBlockReason::Approval
                && current.state != AgentState::Approval;
            if !deleted
                && (reason.holds_terminal() || unsaid)
                && let Some(index) = index
                && self.held_by_dialog(index, current, update)?
            {
                return Ok(());
            }
            // An approval opened as it went, seen by the worker, or only by the
            // agent's bridge, whose refusal names no approval: it waits behind it.
            if !deleted
                && let Some(index) = index
                && self.holds_behind_approval(index, update)
                && (reason == vendetta_protocol::InputBlockReason::Approval
                    || matches!(
                        reason,
                        vendetta_protocol::InputBlockReason::Unavailable
                            | vendetta_protocol::InputBlockReason::NativeInspection
                    ) && self.target(key, false).is_ok_and(|fresh| {
                        fresh.process_key == current.process_key
                            && fresh.state == AgentState::Approval
                    }))
            {
                return self.hold_behind_approval(update, current);
            }
            // It passes by itself: held as data, nothing waits for it. One sent
            // off this thread may have had a /stop since, which it must not outlive.
            if !deleted
                && waiting::passing(given)
                && !self.has(current.provider.as_str(), Capability::ScreenPrompts)
                && let Some(index) = index
                && self.hold_passing(index, update, current, waiting::Block::Reason(given))?
            {
                return Ok(());
            }
            self.refuse_input(update, Refusal::Worker(reason))?;
            if deleted {
                return Ok(());
            }
            // A command that only opens in the terminal: the bridge's own line names it.
            let message = match receipt["message"].as_str() {
                Some(message) if reason == vendetta_protocol::InputBlockReason::TerminalOnly => {
                    message.to_owned()
                }
                _ => reason.message().to_owned(),
            };
            return self.notice(
                &update.destination,
                &format!("Nothing was submitted. {message}"),
            );
        }
        if !(receipt["id"] == current.id && receipt["submitted"] == true) {
            let error = anyhow::anyhow!("Invalid agent input receipt; outcome is uncertain");
            if !self.release_unconfirmed(update, &error)? {
                self.settle_unconfirmed(update, &error, deleted)?;
            }
            return Ok(());
        }
        if self.has(current.provider.as_str(), Capability::Transcripts) {
            match self.live_text.get_mut(key) {
                Some(live) if live.process_key == current.process_key => {
                    if live.cursor.is_none() {
                        live.fresh_start = true;
                    }
                }
                _ => {
                    self.live_text.insert(
                        key.to_owned(),
                        LiveText {
                            process_key: current.process_key.clone(),
                            fresh_start: true,
                            ..LiveText::default()
                        },
                    );
                }
            }
        }
        self.clear_pending_input(key, update.sequence);
        self.accept_input(update)?;
        if deleted {
            return Ok(());
        }
        // A panel held its terminal and was closed so this could go.
        if let Some(panel) = receipt["closed_panel"].as_str() {
            self.notice(
                &update.destination,
                &vendetta_protocol::Blocker::closed_line(panel),
            )?;
        }
        // A command the agent's bridge answered itself: the answer is its reply.
        if let Some(output) = receipt["output"]
            .as_str()
            .filter(|output| !output.trim().is_empty())
        {
            self.notice(&update.destination, output)?;
        }
        if let Some(message) = update.message_id.as_deref() {
            if images_empty {
                self.follow_prompt(&update.destination, message, &receipt);
                let why = serde_json::from_value(receipt["reason"].clone()).ok();
                self.saved_waits(key, current, update, why)?;
            } else {
                // A photo's batch has no read to follow.
                self.end_held(&update.destination, message, None);
            }
        }
        if let Some(pending) = update
            .marks
            .as_ref()
            .filter(|pending| pending.heard.is_some())
            && let Some(id) = update.message_id.as_deref()
        {
            // Local and final, like a voice note's transcript: never replayed.
            let _ = self.effect()?.show_spoken(
                &update.destination,
                id,
                &pending.transcripts(),
                &crate::marks::key(&pending.block()),
            );
        }
        if let Some(transcript) = voice_transcript {
            // Native display is preferred; it is local and final, so a refusal
            // falls back to the notice rather than replaying anything.
            let native = update.message_id.as_deref().is_some_and(|id| {
                self.effect_or_skip().is_some_and(|transport| {
                    transport
                        .show_transcription(&update.destination, id, &transcript)
                        .unwrap_or(false)
                })
            });
            if !native {
                self.notice(
                    &update.destination,
                    &format!("Voice message sent to agent:\n\n{transcript}"),
                )?;
            }
        }
        for (what, ran, heard) in cut {
            self.notice(&update.destination, &super::cut_line(what, ran, heard))?;
        }
        Ok(())
    }
}
