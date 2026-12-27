//! Messages taken from the transport, each under the id its device gave it, until the worker of
//! their agent has them. After a restart the worker is asked for each, and one it never got is
//! sent again by its device, under the same id: the words are nowhere here.

use super::*;
use crate::app_wire::Receipt;

const ASK_AGAIN: Duration = Duration::from_secs(5);

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Owed {
    request: String,
    sequence: i64,
    destination: Destination,
    message: String,
    /// The owner cancelled it, and its worker has yet to say that it never goes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cancel: bool,
    /// The process that took it is gone: its worker is to be asked.
    #[serde(skip)]
    ask: bool,
    /// Its agent ran as far as that process knew.
    #[serde(skip)]
    ran: bool,
    /// How often its worker answered, and did not take it back.
    #[serde(skip)]
    missed: u8,
}

impl State {
    /// Takes over what the process before this one still owed: nothing else tells of those messages.
    pub(super) fn reclaim(&mut self) {
        let mut owed = std::mem::take(&mut self.owed);
        // A stop, a launch or a transcription says itself that it was cut short.
        owed.retain(|owed| {
            let told = self.topics.iter().any(|topic| {
                matches!(
                    topic.pending,
                    Some(
                        Pending::Resume { sequence, .. }
                            | Pending::ConversationReset { sequence, .. }
                            | Pending::Interrupt { sequence }
                            | Pending::Terminate { sequence, .. }
                            | Pending::DeleteTopic { sequence }
                    ) if sequence == owed.sequence
                )
            });
            let spoken = self
                .spoken
                .iter()
                .any(|send| send.sequence == owed.sequence);
            !told && !spoken
        });
        let is_owed = |sequence: i64| owed.iter().any(|owed| owed.sequence == sequence);
        self.update.take_if(|claim| is_owed(claim.sequence));
        for topic in &mut self.topics {
            topic.pending.take_if(
                |pending| matches!(pending, Pending::Input { sequence } if is_owed(*sequence)),
            );
        }
        for held in &mut self.held_inputs {
            held.sequences.retain(|sequence| !is_owed(*sequence));
        }
        self.held_inputs.retain(|held| !held.sequences.is_empty());
        for album in &mut self.albums {
            album.collecting &= !is_owed(album.sequence);
            let behind = owed.iter().filter(|owed| {
                owed.destination == album.destination && owed.sequence > album.sequence
            });
            album.deferred_count = album.deferred_count.saturating_sub(behind.count());
        }
        for owed in &mut owed {
            owed.ask = true;
            owed.ran = self.topics.iter().any(|topic| {
                topic.destination.as_ref() == Some(&owed.destination)
                    && !topic.closed
                    && !matches!(topic.pending, Some(Pending::Terminate { .. }))
            });
        }
        self.owed = owed;
    }

    pub(super) fn valid_owed(&self) -> bool {
        self.owed.iter().all(|owed| {
            owed.sequence >= 0
                && valid_destination(&owed.destination)
                && vendetta_protocol::rpc::conversation::SendMessage::is_request(&owed.request)
        })
    }
}

/// What one computer said of the messages the process before left on their way there.
pub(super) struct Answer {
    standing: crate::backend::Standing,
    /// Of each it was to take back, whether it never goes, else why not.
    back: HashMap<String, std::result::Result<(), String>>,
}

impl Router {
    /// Notes `update` as taken, saved with the offset past it. One that starts a conversation is
    /// not: sent again it would start another.
    pub(super) fn owe(&mut self, update: &Incoming) {
        let bound = self.state.topics.iter().any(|topic| {
            topic.destination.as_ref() == Some(&update.destination)
                && topic.session_known
                && !topic.deleted
        });
        if let (true, Some(request), Some(message)) = (bound, &update.request, &update.message_id) {
            self.state.owed.push(Owed {
                request: request.clone(),
                sequence: update.sequence,
                destination: update.destination.clone(),
                message: message.clone(),
                cancel: false,
                ask: false,
                ran: false,
                missed: 0,
            });
        }
    }

    /// The message `sequence` goes where no worker saves it, or was cancelled: it is not to be sent
    /// again.
    pub(super) fn disown(&mut self, sequence: i64) {
        self.state
            .owed
            .retain(|owed| owed.ask || owed.sequence != sequence);
    }

    /// The messages only this process has: being sent, collected, or behind one of those, a
    /// question, an approval or a voice note.
    fn on_their_way(&self) -> HashSet<i64> {
        let sending = self.sending.iter();
        let sending = sending.flat_map(|send| std::iter::once(&send.update).chain(&send.held));
        let spoken = self.spoken.iter().flat_map(|send| &send.held);
        let held = self.held_prompts.values().flat_map(|held| &held.updates);
        let all = sending.chain(spoken).chain(held).chain(self.collected());
        all.map(|update| update.sequence).collect()
    }

    /// Forgets what is no longer on its way, and settles what the process before left: followed
    /// where its worker has it, else sent again by its device.
    pub(super) fn settle_owed(&mut self) -> Result<()> {
        let before = self.state.owed.len();
        if before > 0 {
            let going = self.on_their_way();
            let owed = &mut self.state.owed;
            owed.retain(|owed| owed.ask || going.contains(&owed.sequence));
        }
        let mut settled = Vec::new();
        let mut unsure = Vec::new();
        for owed in self.state.owed.iter().filter(|owed| owed.ask) {
            match self.owed_key(owed) {
                // Its computer was removed, and may have run it.
                Some(key) if self.chats.deleted.contains(key) => unsure.push(owed.clone()),
                Some(_) => {}
                None => settled.push((owed.clone(), None)),
            }
        }
        let mut waits = Vec::new();
        let mut answered = Vec::new();
        self.owed_answers.retain(|computer, answers| {
            use std::sync::mpsc::TryRecvError;
            match answers.try_recv() {
                Ok(answer) => answered.push((computer.clone(), answer)),
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => {}
            }
            false
        });
        let mut cancelled = Vec::new();
        for (computer, answer) in &answered {
            let why = answer.standing.why();
            for at in 0..self.state.owed.len() {
                let owed = self.state.owed[at].clone();
                if !owed.ask || self.owed_key(&owed).map(|key| computer_of(key)) != Some(computer) {
                    continue;
                }
                let away = (owed.destination.clone(), owed.message.clone(), why);
                match (
                    answer.back.get(&owed.request),
                    answer.standing.of(&owed.request),
                ) {
                    (Some(Ok(())), _) => cancelled.push(owed),
                    (_, None) => waits.push(away),
                    // Not taken back, and not there: it may have arrived.
                    (Some(Err(_)), Some(None)) => unsure.push(owed),
                    (Some(Err(why)), Some(listed)) => {
                        let _ = self.notice(&owed.destination, receipts::not_withdrawn(why));
                        settled.push((owed, listed));
                    }
                    // Its worker answers, and twice could not take it back: nobody can say.
                    (None, _) if owed.cancel && owed.missed > 1 => unsure.push(owed),
                    (None, _) if owed.cancel => {
                        self.state.owed[at].missed += 1;
                        waits.push(away);
                    }
                    (None, Some(listed)) => settled.push((owed, listed)),
                }
            }
        }
        for owed in cancelled {
            self.state
                .owed
                .retain(|other| other.sequence != owed.sequence);
            self.save()?;
            self.end_held(&owed.destination, &owed.message, Some(Receipt::Cancelled));
        }
        for (destination, message, why) in waits {
            self.show_away(&destination, &message, why)?;
        }
        for owed in unsure {
            self.state
                .owed
                .retain(|other| other.sequence != owed.sequence);
            self.save()?;
            self.end_held(&owed.destination, &owed.message, None);
            if self.transport.capabilities().owner_chat {
                let transport = self.effect()?;
                let _ = transport.acknowledge_input(
                    &owed.destination,
                    &owed.message,
                    InputOutcome::Rejected,
                );
            }
            if !self.notice_pending(&owed.destination) {
                let _ = self.notice(&owed.destination, input::UNCONFIRMED);
            }
        }
        for (owed, standing) in settled {
            self.state
                .owed
                .retain(|other| other.sequence != owed.sequence);
            self.save()?;
            self.active()?;
            if let Some(listed) = standing {
                self.follow_prompt(&owed.destination, &owed.message, &listed);
                continue;
            }
            self.end_held(&owed.destination, &owed.message, None);
            // Sent again it would start an agent that someone closed after it.
            if owed.ran && self.closed_since(&owed) {
                if self.transport.capabilities().owner_chat {
                    let _ = self.effect()?.acknowledge_input(
                        &owed.destination,
                        &owed.message,
                        InputOutcome::Rejected,
                    );
                }
                if !self.notice_pending(&owed.destination) {
                    let _ = self.notice(&owed.destination, "A message here did not reach the agent before it was closed, so it was not sent. Send it again to start the agent.");
                }
                continue;
            }
            let again = self
                .effect()?
                .input_lost(&owed.destination, &owed.message, &owed.request)
                .unwrap_or(false);
            if !again && !self.notice_pending(&owed.destination) {
                let _ = self.notice(&owed.destination, "A message here was cut short by a restart of Vendetta and did not reach the agent. Send it again.");
            }
        }
        if self.state.owed.len() != before {
            self.save()?;
        }
        self.ask_owed()
    }

    /// Whether someone closed the agent that `owed` was for.
    fn closed_since(&mut self, owed: &Owed) -> bool {
        let Some(key) = self.owed_key(owed).cloned() else {
            return false;
        };
        let runs = self.discover().is_ok_and(|agents| {
            let mut agents = agents.iter();
            agents.any(|agent| agent.conversation_key == key)
        });
        let ended = (!runs).then(|| self.exit_entry(&key).ok().flatten());
        ended.flatten().is_some_and(|entry| entry["closed"] == true)
    }

    /// The conversation to ask about `owed`: none once its chat is gone.
    fn owed_key(&self, owed: &Owed) -> Option<&String> {
        let mut topics = self.state.topics.iter();
        let topic = topics.find(|topic| topic.destination.as_ref() == Some(&owed.destination));
        topic.map(|topic| &topic.conversation_key)
    }

    /// Notes whether the message `sequence` is cancelled, for a restart before its worker answers.
    pub(super) fn owe_cancel(&mut self, sequence: i64, cancel: bool) -> Result<()> {
        for owed in &mut self.state.owed {
            if owed.sequence == sequence {
                owed.cancel = cancel;
            }
        }
        self.save()
    }

    /// Cancels a message the process before left on its way; false for any other.
    pub(super) fn cancel_owed(&mut self, destination: &Destination, message: &str) -> Result<bool> {
        let mut owed = self.state.owed.iter().filter(|owed| owed.ask);
        let owed = owed.find(|owed| owed.destination == *destination && owed.message == message);
        let Some(sequence) = owed.map(|owed| owed.sequence) else {
            return Ok(false);
        };
        self.owe_cancel(sequence, true)?;
        Ok(true)
    }

    /// Whether the owner cancelled a message that is still on its way.
    pub(super) fn is_cancelled(&self, destination: &Destination, message: &str) -> bool {
        let mut owed = self.state.owed.iter().filter(|owed| owed.cancel);
        owed.any(|owed| owed.destination == *destination && owed.message == message)
    }

    /// Asks each computer for what the process before left there, side by side
    /// and beside this thread: a slow one holds up no chat of another.
    fn ask_owed(&mut self) -> Result<()> {
        let again = vendetta_protocol::deadline("OWED_AGAIN", ASK_AGAIN);
        let mut asks: HashMap<String, (String, Vec<Owed>)> = HashMap::new();
        for owed in self.state.owed.iter().filter(|owed| owed.ask) {
            let Some(key) = self.owed_key(owed) else {
                continue;
            };
            let ask = asks.entry(computer_of(key).to_owned());
            let (_, theirs) = ask.or_insert_with(|| (key.clone(), Vec::new()));
            theirs.push(owed.clone());
        }
        for (computer, (key, theirs)) in asks {
            let asked = self.owed_asked.get(&computer);
            if self.owed_answers.contains_key(&computer)
                || asked.is_some_and(|at| at.elapsed() < again)
            {
                continue;
            }
            self.owed_asked.insert(computer.clone(), Instant::now());
            let (tx, rx) = std::sync::mpsc::channel();
            let control = self.control.clone();
            let inbox = self.observed.inbox().cloned();
            vendetta_instance::Builder::new()
                .name("owed-messages".into())
                .spawn(move || {
                    let mut back = HashMap::new();
                    for owed in theirs.iter().filter(|owed| owed.cancel) {
                        // One that does not answer is asked no more this time.
                        let Some(taken) = control.take_back(&key, &owed.request) else {
                            break;
                        };
                        back.insert(owed.request.clone(), taken);
                    }
                    let requests: Vec<String> =
                        theirs.into_iter().map(|owed| owed.request).collect();
                    let standing = control.standing(&key, &requests);
                    let _ = tx.send(Answer { standing, back });
                    if let Some(inbox) = inbox {
                        inbox.notify();
                    }
                })?;
            self.owed_answers.insert(computer, rx);
        }
        Ok(())
    }
}

/// The computer the conversation `key` is on, none for the worker's own.
fn computer_of(key: &str) -> &str {
    vendetta_protocol::worker_identity(key).map_or("", |(worker, _)| worker)
}
