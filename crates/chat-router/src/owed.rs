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
        for album in &mut self.albums {
            album.collecting &= !is_owed(album.sequence);
            let behind = owed.iter().filter(|owed| {
                owed.destination == album.destination && owed.sequence > album.sequence
            });
            album.deferred_count = album.deferred_count.saturating_sub(behind.count());
        }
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

    /// The message `request` goes where no worker saves it: sent again, it could run twice.
    pub(super) fn disown(&mut self, request: Option<&str>) {
        self.state
            .owed
            .retain(|owed| owed.ask || Some(owed.request.as_str()) != request);
    }

    /// How the message `request` stands with the worker of the conversation `key`: none while that
    /// does not answer, an inner none when it has no such message.
    pub(super) fn standing(&mut self, key: &str, request: &str) -> Option<Option<Value>> {
        let mut listed = self
            .call("prompts", json!({"conversation_key": key}))
            .ok()?;
        let mut listed: Vec<Value> = serde_json::from_value(listed["prompts"].take()).ok()?;
        // Another computer's go by its name too.
        let at = listed.iter().position(|listed| {
            listed["prompt"].as_str().is_some_and(|prompt| {
                prompt == request
                    || prompt
                        .strip_suffix(request)
                        .is_some_and(|name| name.ends_with(['/', ':']))
            })
        });
        Some(at.map(|at| listed.swap_remove(at)))
    }

    /// What only this process has: being sent, collected, or behind one of those.
    fn on_their_way(&self) -> impl Iterator<Item = &Incoming> {
        let sending = self.sending.iter();
        let spoken = self.spoken.iter().flat_map(|send| &send.held);
        sending
            .flat_map(|send| std::iter::once(&send.update).chain(&send.held))
            .chain(spoken)
            .chain(self.collected())
    }

    /// Forgets what is no longer on its way, and settles what the process before left: followed
    /// where its worker has it, else sent again by its device.
    pub(super) fn settle_owed(&mut self) -> Result<()> {
        let before = self.state.owed.len();
        let mut owed = std::mem::take(&mut self.state.owed);
        owed.retain(|owed| {
            owed.ask
                || self
                    .on_their_way()
                    .any(|update| update.request.as_ref() == Some(&owed.request))
        });
        self.state.owed = owed;
        let due = self
            .owed_asked
            .is_none_or(|at| at.elapsed() >= vendetta_protocol::deadline("OWED_AGAIN", ASK_AGAIN));
        let asks: Vec<Owed> = self
            .state
            .owed
            .iter()
            .filter(|owed| owed.ask && due)
            .cloned()
            .collect();
        if !asks.is_empty() {
            self.owed_asked = Some(Instant::now());
        }
        for owed in asks {
            let topic = self
                .state
                .topics
                .iter()
                .find(|topic| topic.destination.as_ref() == Some(&owed.destination));
            let key = topic.map(|topic| topic.conversation_key.clone());
            let standing = match key {
                Some(key) => self.standing(&key, &owed.request),
                None => Some(None),
            };
            let Some(standing) = standing else {
                continue;
            };
            self.state
                .owed
                .retain(|other| other.sequence != owed.sequence);
            self.save()?;
            self.active()?;
            if let Some(listed) = standing {
                self.follow_prompt(&owed.destination, &owed.message, &listed);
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
        Ok(())
    }
}
