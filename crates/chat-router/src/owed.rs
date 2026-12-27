//! Messages taken from the transport, each under the id its device gave it, until the worker of
//! their agent has them. After a restart the worker is asked for each, and one it never got is
//! sent again by its device, under the same id: the words are nowhere here.

use super::*;

const ASK_AGAIN: Duration = Duration::from_secs(5);

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Owed {
    request: String,
    sequence: i64,
    destination: Destination,
    message: String,
    /// The process that took it is gone: its worker is to be asked.
    #[serde(skip)]
    ask: bool,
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
        for owed in &mut owed {
            owed.ask = true;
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

/// The message `request` among those its worker has.
pub(super) fn listed(prompts: Vec<Value>, request: &str) -> Option<Value> {
    // Another computer's go by its name too.
    prompts.into_iter().find(|listed| {
        listed["prompt"].as_str().is_some_and(|prompt| {
            prompt == request
                || prompt
                    .strip_suffix(request)
                    .is_some_and(|name| name.ends_with(['/', ':']))
        })
    })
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
                ask: false,
            });
        }
    }

    /// The message `sequence` goes where no worker saves it: sent again, it could run twice.
    pub(super) fn disown(&mut self, sequence: i64) {
        self.state
            .owed
            .retain(|owed| owed.ask || owed.sequence != sequence);
    }

    /// Forgets what is no longer on its way, and settles what the process before left: followed
    /// where its worker has it, else sent again by its device.
    pub(super) fn settle_owed(&mut self) -> Result<()> {
        let before = self.state.owed.len();
        let mut owed = std::mem::take(&mut self.state.owed);
        owed.retain(|owed| {
            owed.ask
                || self.sending.iter().any(|send| {
                    send.update.sequence == owed.sequence
                        || send.held.iter().any(|held| held.sequence == owed.sequence)
                })
        });
        self.state.owed = owed;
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
        let mut away = Vec::new();
        while let Some(answers) = &self.owed_answers {
            let (key, prompts) = match answers.try_recv() {
                Ok(answer) => answer,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.owed_answers = None;
                    break;
                }
            };
            for owed in self.state.owed.iter().filter(|owed| owed.ask) {
                if self.owed_key(owed) != Some(&key) {
                    continue;
                }
                match &prompts {
                    Some(prompts) => {
                        settled.push((owed.clone(), listed(prompts.clone(), &owed.request)));
                    }
                    None => away.push((owed.destination.clone(), owed.message.clone())),
                }
            }
        }
        for (destination, message) in away {
            self.show_away(&destination, &message)?;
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

    /// The conversation to ask about `owed`: none once its chat is gone.
    fn owed_key(&self, owed: &Owed) -> Option<&String> {
        let mut topics = self.state.topics.iter();
        let topic = topics.find(|topic| topic.destination.as_ref() == Some(&owed.destination));
        topic.map(|topic| &topic.conversation_key)
    }

    /// Asks the workers for what the process before left, beside this thread: one that is slow
    /// holds up no chat.
    fn ask_owed(&mut self) -> Result<()> {
        let again = vendetta_protocol::deadline("OWED_AGAIN", ASK_AGAIN);
        if self.owed_answers.is_some() || self.owed_asked.is_some_and(|at| at.elapsed() < again) {
            return Ok(());
        }
        let owed = self.state.owed.iter().filter(|owed| owed.ask);
        let keys: std::collections::BTreeSet<String> = owed
            .filter_map(|owed| self.owed_key(owed).cloned())
            .collect();
        if keys.is_empty() {
            return Ok(());
        }
        self.owed_asked = Some(Instant::now());
        let (tx, rx) = std::sync::mpsc::channel();
        let control = self.control.clone();
        let inbox = self.observed.inbox().cloned();
        vendetta_instance::Builder::new()
            .name("owed-messages".into())
            .spawn(move || {
                for key in keys {
                    let prompts = control.prompts_of(&key);
                    if tx.send((key, prompts)).is_err() {
                        return;
                    }
                    if let Some(inbox) = &inbox {
                        inbox.notify();
                    }
                }
            })?;
        self.owed_answers = Some(rx);
        Ok(())
    }
}
