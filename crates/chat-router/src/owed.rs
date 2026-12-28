//! Messages taken from the transport, each under the id its device gave it, until the worker of
//! their agent has them. After a restart the worker is asked for each, and one it never got is
//! sent again by its device, or given again by its platform (`Capabilities::gives_again`), under
//! the same id: the words are nowhere here.

use super::*;
use crate::{Lost, app_wire::Receipt};

const ASK_AGAIN: Duration = Duration::from_secs(5);
const CLOSED: &str = "A message here did not reach the agent before it was closed, so it was not sent. Send it again to start the agent.";
const CUT_SHORT: &str = "A message here was cut short by a restart of Vendetta and did not reach the agent. Send it again.";

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Owed {
    request: String,
    sequence: i64,
    destination: Destination,
    message: String,
    /// Of one written in the main chat: the Master's conversation then, as no chat names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    master: Option<String>,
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

impl Owed {
    /// Whether it went to the conversation of `topic`.
    fn is_of(&self, topic: &Topic) -> bool {
        match &self.master {
            Some(key) => topic.conversation_key == *key,
            None => topic.destination.as_ref() == Some(&self.destination),
        }
    }
}

impl State {
    /// Takes over what the process before this one still owed: nothing else tells of those messages.
    pub(super) fn reclaim(&mut self) {
        let mut owed = std::mem::take(&mut self.owed);
        // A stop or a transcription says itself that it was cut short. A launch does not: the
        // message it was for never went, and waits for it once sent again.
        owed.retain(|owed| {
            let told = self.topics.iter().any(|topic| {
                matches!(
                    topic.pending,
                    Some(
                        Pending::ConversationReset { sequence, .. }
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
                owed.is_of(topic)
                    && !topic.closed
                    && !matches!(topic.pending, Some(Pending::Terminate { .. }))
            });
        }
        self.owed = owed;
    }

    pub(super) fn owes(&self, message: &str) -> bool {
        self.owed.iter().any(|owed| owed.message == message)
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
        let mut topics = self.state.topics.iter();
        let topic = topics.find(|topic| {
            self.chat_of(topic, &update.destination) && topic.session_known && !topic.deleted
        });
        let Some(topic) = topic else {
            return;
        };
        let own = topic.destination.as_ref() == Some(&update.destination);
        let master = (!own).then(|| topic.conversation_key.clone());
        // An answer or a command is not a message its worker could know again.
        if self.transport.capabilities().gives_again
            && (!self.is_for_agent(update)
                || self.state.session_draft.as_ref() == Some(&update.destination))
        {
            return;
        }
        if let (Some(request), Some(message)) = (&update.request, &update.message_id) {
            self.state.owed.push(Owed {
                request: request.clone(),
                sequence: update.sequence,
                destination: update.destination.clone(),
                message: message.clone(),
                master,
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
        let mut owed = self.state.owed.iter();
        let Some(request) = owed.find(|owed| owed.sequence == sequence) else {
            return;
        };
        // An album's members share theirs.
        let request = request.request.clone();
        self.state
            .owed
            .retain(|owed| owed.ask || owed.request != request);
    }

    /// Keeps `update` for later if an earlier message of its chat is yet to be settled: only its
    /// note, as its platform gives it again. False where it goes on now.
    pub(super) fn wait_behind_owed(&mut self, update: &Incoming) -> Result<bool> {
        if !self.transport.capabilities().gives_again {
            return Ok(false);
        }
        let mut ahead: Vec<&String> = (self.state.owed.iter())
            .filter(|owed| owed.ask && owed.destination == update.destination)
            .map(|owed| &owed.request)
            .collect();
        ahead.dedup();
        let own = |owed: &Owed| owed.sequence == update.sequence;
        if ahead.is_empty() || !self.state.owed.iter().any(own) {
            return Ok(false);
        }
        let full = ahead.len() >= crate::spoken::MAX_HELD;
        if full
            && !ahead
                .iter()
                .any(|ahead| Some(*ahead) == update.request.as_ref())
        {
            self.disown(update.sequence);
            self.rejected_input(update, Refusal::VoiceFull, "16 messages already wait here since Vendetta restarted. This one was not sent; send it again once they went.")?;
            return Ok(true);
        }
        if let Some(owed) = self.state.owed.iter_mut().find(|owed| own(owed)) {
            owed.ask = true;
        }
        Ok(true)
    }

    /// A Stop of the conversation `key`: what the process before left there does not go.
    pub(super) fn stop_owed(&mut self, key: &str) {
        if !self.transport.capabilities().gives_again {
            return;
        }
        for at in 0..self.state.owed.len() {
            let owed = &self.state.owed[at];
            if owed.ask && self.owed_key(owed).is_some_and(|own| own == key) {
                self.state.owed[at].cancel = true;
            }
        }
    }

    /// The same for the chat `destination`, whose agent is not known now.
    pub(super) fn stop_owed_at(&mut self, destination: &Destination) {
        if self.transport.capabilities().gives_again {
            for owed in &mut self.state.owed {
                owed.cancel |= owed.ask && owed.destination == *destination;
            }
        }
    }

    /// The messages the platform is to keep, by sequence.
    pub(super) fn owed_sequences(&self) -> Vec<i64> {
        self.state.owed.iter().map(|owed| owed.sequence).collect()
    }

    /// The messages only this process has: being sent, collected, or behind one of those, a
    /// question, an approval or a voice note.
    fn on_their_way(&self) -> HashSet<i64> {
        let sending = self.sending.iter();
        let sending = sending.flat_map(|send| std::iter::once(&send.update).chain(&send.held));
        let spoken = self.spoken.iter().flat_map(|send| &send.held);
        let held = self.held_prompts.values().flat_map(|held| &held.updates);
        let all = sending.chain(spoken).chain(held).chain(self.collected());
        // An album under one id is on its way whole.
        let whole = |update: &'_ Incoming| {
            let members = update.album.iter();
            let same = members.filter(|member| member.request == update.request);
            let own = std::iter::once(update.sequence);
            own.chain(same.map(|member| member.sequence))
                .collect::<Vec<_>>()
        };
        all.flat_map(whole).collect()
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
                let Some(key) = self
                    .owed_key(&owed)
                    .filter(|key| computer_of(key) == computer)
                else {
                    continue;
                };
                if !owed.ask {
                    continue;
                }
                let listed = answer.standing.of(key, &owed.request);
                let away = (owed.destination.clone(), owed.message.clone(), why);
                match (answer.back.get(&owed.request), listed) {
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
        let gives_again = self.transport.capabilities().gives_again;
        let mut stopped: Vec<Destination> = Vec::new();
        for owed in cancelled {
            if gives_again && !stopped.contains(&owed.destination) {
                stopped.push(owed.destination.clone());
            }
            self.state
                .owed
                .retain(|other| other.sequence != owed.sequence);
            self.save()?;
            self.end_held(&owed.destination, &owed.message, Some(Receipt::Cancelled));
        }
        for destination in stopped {
            let _ = self.notice(&destination, "Stopped: what waited here was not sent.");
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
            let _ = self.notice(&owed.destination, input::UNCONFIRMED);
        }
        let mut lost = Vec::new();
        for (owed, standing) in settled {
            if gives_again && standing.is_none() {
                lost.push(owed);
                continue;
            }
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
                let _ = self.notice(&owed.destination, CLOSED);
                continue;
            }
            let again = self
                .effect()?
                .input_lost(&owed.destination, &owed.message, &owed.request)
                .is_ok_and(|lost| matches!(lost, Lost::Asked));
            if !again {
                let _ = self.notice(&owed.destination, CUT_SHORT);
            }
        }
        self.give_again(lost)?;
        if self.state.owed.len() != before {
            self.save()?;
        }
        self.ask_owed()
    }

    /// Takes each of `lost` anew from its platform, in the order they came, under the id it had: its
    /// worker never got it. One that can't be read now waits, and what came after it in its chat.
    fn give_again(&mut self, mut lost: Vec<Owed>) -> Result<()> {
        if lost.is_empty() || self.discover().is_err() {
            return Ok(());
        }
        lost.sort_by_key(|owed| owed.sequence);
        while !lost.is_empty() {
            let request = lost[0].request.clone();
            // The members of an album go together, or not at all.
            let (whole, rest): (Vec<_>, Vec<_>) =
                lost.into_iter().partition(|owed| owed.request == request);
            lost = rest;
            let first = &whole[0];
            let destination = first.destination.clone();
            if let Some(master) = &first.master {
                // Not listed yet, another would be started for it.
                if self.partial_listing {
                    continue;
                }
                self.last_master.get_or_insert_with(|| master.clone());
            }
            let behind = self.state.owed.iter().any(|owed| {
                owed.ask
                    && owed.destination == destination
                    && owed.sequence < first.sequence
                    && owed.request != request
            });
            if behind {
                continue;
            }
            let given = match first.ran && self.closed_since(first) {
                true => Ok(Err(CLOSED)),
                false => self.given_again(&whole),
            };
            self.active()?;
            // Asked for again with its worker's next answer.
            let Ok(given) = given else {
                continue;
            };
            let updates = match given {
                Ok(updates) => updates,
                Err(why) => {
                    self.state.owed.retain(|owed| owed.request != request);
                    self.save()?;
                    let _ = self.notice(&destination, why);
                    continue;
                }
            };
            // Its agent can't be looked for: it stays noted until it can.
            if self.reopen_album(&updates[0]).is_err() {
                continue;
            }
            for owed in &mut self.state.owed {
                owed.ask &= owed.request != request;
            }
            for update in &updates {
                if !self.collect_album(update)? {
                    self.dispatch_collected_input(update)?;
                }
            }
        }
        Ok(())
    }

    /// The messages `whole` as their platform has them, or what the owner is told where it lost one;
    /// an error where it can't tell now.
    fn given_again(
        &mut self,
        whole: &[Owed],
    ) -> Result<std::result::Result<Vec<Incoming>, &'static str>> {
        let mut updates = Vec::new();
        for owed in whole {
            let lost =
                self.effect()?
                    .input_lost(&owed.destination, &owed.message, &owed.request)?;
            let Lost::Here(update) = lost else {
                return Ok(Err(CUT_SHORT));
            };
            let update = Incoming {
                sequence: owed.sequence,
                request: Some(owed.request.clone()),
                message_id: Some(owed.message.clone()),
                history: None,
                ..*update
            };
            // Edited since, it may be a command by now: that is not run late.
            if update.destination != owed.destination
                || !self.owned(&update)
                || !self.is_for_agent(&update)
            {
                return Ok(Err(CUT_SHORT));
            }
            updates.push(update);
        }
        Ok(Ok(updates))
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
        let topic = topics.find(|topic| owed.is_of(topic));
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
