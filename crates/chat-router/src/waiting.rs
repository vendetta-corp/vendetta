//! What waits in a chat for an agent (behind a dialog, a resume, a voice note
//! or a send) once that agent's process stops: dropped by a Stop from
//! anywhere, carried over a restart, and otherwise said not to have gone.

use super::*;
use vendetta_protocol::rpc::agents::EndedBy;

/// How long input waits for an agent that left the listing without proof of
/// its exit, or for a restarted one's new process.
pub(super) const LOST_WAIT: Duration = Duration::from_secs(120);

/// Nothing can go to a conversation's agent yet, for this reason, which passes by itself.
#[derive(Debug)]
pub(super) struct NotYet(String);

impl NotYet {
    pub(super) fn because(why: &str) -> anyhow::Error {
        Self(why.to_owned()).into()
    }
}

impl std::fmt::Display for NotYet {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for NotYet {}

/// `error`, met before anything was sent: one that only says that nobody answered passes.
pub(super) fn unsent(error: anyhow::Error) -> anyhow::Error {
    match sandboxes::refused(&error).is_none() && delivery_diagnostics::unanswered(&error) {
        true => NotYet::because("Vendetta can't reach its agent this moment"),
        false => error,
    }
}

/// Why what `error` stopped can't go yet, nothing of it sent; none when that does not pass by
/// itself.
pub(super) fn passes(error: &anyhow::Error) -> Option<String> {
    let why = match error.downcast_ref::<NotYet>() {
        Some(NotYet(why)) => why.clone(),
        None => sandboxes::refused(error)
            .filter(|refused| refused.passes())?
            .to_string(),
    };
    let mut rest = why.trim_end_matches('.').chars();
    let first = rest.next()?.to_lowercase();
    Some(first.chain(rest).collect())
}

/// What becomes of the input held for a process that no longer takes it.
enum Lost {
    /// It may be back: ask again.
    Wait,
    /// Its conversation runs in this new process, which takes it.
    Moved(String),
    /// It goes as if it came now, which restores the conversation.
    Send,
    /// It is dropped, for this reason.
    Drop(&'static str),
}

/// Whether a Stop or restart is ending `agent` now. One that did not in the
/// time an uncertain operation may block a chat is given up: it runs on, takes
/// messages, and may be stopped again.
pub(super) fn stopping(agent: &Agent) -> bool {
    agent.stopping_ms.is_some() && !outlived_stop(agent)
}

fn outlived_stop(agent: &Agent) -> bool {
    let most = i64::try_from(fence_expiry::FENCE_TIMEOUT.as_millis()).unwrap_or(i64::MAX);
    agent
        .stopping_ms
        .is_some_and(|since| vendetta_protocol::now_ms_i64().saturating_sub(since) >= most)
}

/// Whether a worker's refusal, nothing typed, passes by itself: the state not
/// known this moment, the harness's bridge settling, someone typing in its
/// terminal just now, or no reason at all.
pub(super) fn passing(reason: Option<vendetta_protocol::InputBlockReason>) -> bool {
    use vendetta_protocol::InputBlockReason::{Busy, NativeInspection, UnknownState};
    matches!(reason, None | Some(Busy | NativeInspection | UnknownState))
}

/// What a message waits for, as the agent's worker says, `name` its harness.
pub(super) fn words(name: &str, reason: Option<vendetta_protocol::InputBlockReason>) -> String {
    use vendetta_protocol::InputBlockReason::{
        Approval, NativeInspection, QuestionPending, Unavailable, UnknownState,
    };
    match reason {
        Some(Approval) => format!("{name} asks for approval"),
        Some(QuestionPending) => format!("{name} asks a question"),
        None | Some(NativeInspection | UnknownState | Unavailable) => {
            format!("{name} can't take it this moment")
        }
        Some(reason) => reason.message().trim_end_matches('.').to_owned(),
    }
}

/// Whether `/stop` ends `agent` in the owner's chats: not while it is known to ask.
pub(super) fn stop_ends(agent: &Agent) -> bool {
    !agent.question_pending && agent.state != AgentState::Approval
}

/// What a chat that marks no message says of `count` that wait, `why` first, and
/// whether `/stop` `ends` the agent there.
pub(super) fn wait_line(why: &str, count: usize, ends: bool) -> String {
    let goes = match count {
        1 => "Your message goes",
        _ => "Your messages go",
    };
    let stop = if ends {
        "/stop drops what waits and ends the agent."
    } else {
        "/stop drops what waits."
    };
    format!("{why}. {goes} once it can. {stop}")
}

/// What a chat says of `count` messages dropped for a stop.
pub(super) fn dropped_line(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("The message that waited for the agent was dropped.".to_owned()),
        _ => Some(format!(
            "The {count} messages that waited for the agent were dropped."
        )),
    }
}

/// Why an agent takes no message now.
#[derive(Clone, Copy)]
pub(super) enum Block {
    /// Its worker did not answer the look.
    Unread,
    /// As its worker says; `None` when it names no reason.
    Reason(Option<vendetta_protocol::InputBlockReason>),
}

/// How the messages held for a conversation wait: carried over when the first
/// is tried and has to wait again.
#[derive(Default)]
pub(super) struct Wait {
    /// What for, as the messages show it.
    pub(super) why: Option<String>,
    /// Since when, for what no card or notice of its own tells of.
    pub(super) since: Option<Instant>,
    /// Whether the chat was told of a wait that should pass by itself, and of
    /// one that may need the owner.
    pub(super) told: [bool; 2],
    /// Whether it ever waited so: then `/stop` drops it, as the chat is told,
    /// also where that ends no agent.
    pub(super) stop_drops: bool,
    /// Whether its agent was known to have ended, or to be ending, as the first was sent: only then
    /// is a stop no reason to drop it.
    pub(super) ended: Option<bool>,
    /// Before this the first is not tried again.
    pub(super) next_try: Option<Instant>,
}

/// The longest pause between two tries of a message its ready agent refuses.
const MOST_BETWEEN_TRIES: Duration = Duration::from_secs(30);

/// The pause after `times` such tries in a row: `first`, then double each time.
pub(super) fn between_tries(first: Duration, times: u32) -> Duration {
    let doubled = 2_u32.saturating_pow(times.saturating_sub(1));
    first.saturating_mul(doubled).min(MOST_BETWEEN_TRIES)
}

/// A `/stop` that waits until its agent's state is known.
pub(super) struct HeldStop {
    update: Incoming,
    pub(super) process_key: String,
    since: Instant,
}

impl Router {
    /// Takes a `/stop` for an agent whose state is not known this moment: what
    /// waited for it is dropped at once, and the stop follows as soon as it is.
    pub(super) fn hold_stop(&mut self, update: &Incoming, agent: &Agent) -> Result<()> {
        let key = agent.conversation_key.clone();
        let dropped = self.drop_waiting(&key)?;
        let stop = HeldStop {
            update: update.clone(),
            process_key: agent.process_key.clone(),
            since: Instant::now(),
        };
        if let Some(earlier) = self.held_stops.insert(key.clone(), stop) {
            self.release_held_input(&key, earlier.update.sequence);
        }
        self.record_held_input(&key, &update.destination, update.sequence)?;
        let dropped = dropped.map_or(String::new(), |dropped| format!("{dropped} "));
        self.notice(
            &update.destination,
            &format!("{dropped}The stop follows as soon as Vendetta sees what the agent is doing."),
        )
    }

    /// Carries out each `/stop` that waited, once its agent's state is known or
    /// it is no longer that agent's. What was sent after it goes on waiting: for
    /// the agent, or for its exit when the stop ends it. One waited for in vain
    /// is said.
    pub(super) fn retry_stops(&mut self) -> Result<()> {
        if self.held_stops.is_empty() {
            return Ok(());
        }
        let agents = self.discover()?;
        let keys: Vec<String> = self.held_stops.keys().cloned().collect();
        for key in keys {
            let stop = &self.held_stops[&key];
            let unknown = agents.iter().any(|agent| {
                agent.conversation_key == key
                    && agent.process_key == stop.process_key
                    && agent.state == AgentState::Unknown
                    && !stopping(agent)
            });
            if unknown && stop.since.elapsed() < self.stop_wait {
                continue;
            }
            let stop = self.held_stops.remove(&key).unwrap();
            self.release_held_input(&key, stop.update.sequence);
            self.save()?;
            if unknown {
                self.notice(&stop.update.destination, "Not stopped: Vendetta still can't see what the agent is doing. Send /stop to try again.")?;
                continue;
            }
            // The stop drops what waits, but not what was sent after it.
            let later = self.held_prompts.remove(&key);
            let update = stop.update;
            self.refused = None;
            self.state.update = Some(UpdateClaim {
                sequence: update.sequence,
                destination: update.destination.clone(),
            });
            self.save()?;
            let mut result = self.handle_input(&update, None);
            if let Some(mut later) = later {
                // Refused, the stop ended nothing: they wait for the agent.
                let ends = self.state.topics.iter().any(|topic| {
                    topic.conversation_key == key
                        && matches!(topic.pending, Some(Pending::Terminate { .. }))
                });
                later.after_exit = ends || self.stopped(&later.process_key);
                self.held_prompts.insert(key.clone(), later);
            }
            if let Err(error) = &result {
                self.active()?;
                delivery_event(DeliveryEvent::HandlerFailed, &update, Some(error));
                if self.release_unconfirmed(&update, error)? {
                    result = Ok(());
                }
            }
            self.settle_held(&key, &update);
            self.state.update = None;
            self.save()?;
            if result.is_err() {
                self.notice(&update.destination, "The /stop could not be completed and will not be repeated by itself. Check the agent before you send it again.")?;
            }
        }
        Ok(())
    }

    /// Whether a Stop ended `process`, or is ending it now. One that outlived
    /// its stop is not being ended, also while a listing misses it.
    pub(super) fn stopped(&mut self, process: &str) -> bool {
        let gone = self.control.process_gone(process);
        gone.ended == Some(EndedBy::Stopped)
            && (gone.gone
                || !(self.outlived.contains(process)
                    || self.discover().is_ok_and(|agents| {
                        agents
                            .iter()
                            .any(|agent| agent.process_key == process && outlived_stop(agent))
                    })))
    }

    /// Whether a restart is bringing the conversation of topic `index` back: its
    /// process is no longer listed, and the new one not yet. Resuming it here
    /// would compete. Not one looked for in vain for `lost_wait`.
    pub(super) fn restarting(&mut self, index: usize) -> bool {
        let topic = &self.state.topics[index];
        let (key, process) = (topic.conversation_key.clone(), topic.process_key.clone());
        if self.control.process_gone(&process).ended != Some(EndedBy::Restarted)
            || self
                .discover()
                .is_ok_and(|agents| agents.iter().any(|agent| agent.conversation_key == key))
        {
            return false;
        }
        let since = self
            .restarts
            .entry(process)
            .or_insert_with(|| Some(Instant::now()));
        since.is_some_and(|since| since.elapsed() < self.lost_wait)
    }

    /// Whether a restart ended `process`, also one that did not resume it.
    pub(super) fn ended_by_restart(&mut self, process: &str) -> bool {
        self.control
            .process_gone(process)
            .ended
            .is_some_and(EndedBy::restart)
    }

    /// Whether `process`, of the conversation `key`, is gone with no Stop or
    /// restart that brings it back, so that `update`, which waited for it,
    /// restores the conversation.
    pub(super) fn restores_exited(&mut self, key: &str, process: &str, update: &Incoming) -> bool {
        let gone = self.control.process_gone(process);
        match gone.ended {
            Some(ended) => ended == EndedBy::Unresumed,
            None => gone.gone && self.restores_once(key, update.sequence),
        }
    }

    /// Whether a chat bound to the conversation and process `before` is bound to
    /// `now` only since a restart replaced that process.
    pub(super) fn replaced_by_restart(
        &mut self,
        before: &Option<(String, String)>,
        now: &Option<(String, String)>,
    ) -> bool {
        matches!((before, now), (Some((key, process)), Some((same, _)))
            if key == same && self.ended_by_restart(process))
    }

    /// An album bound to a process that a restart replaced since, bound to the
    /// new one instead; none for any other input, or before that one is listed.
    pub(super) fn over_restart(&mut self, update: &Incoming) -> Option<Incoming> {
        let (key, process) = update.album_target.as_ref()?;
        if !self.ended_by_restart(process) {
            return None;
        }
        let agents = self.discover().ok()?;
        let agent = agents.iter().find(|agent| agent.conversation_key == *key)?;
        if agent.process_key == *process || !unique(&agents, agent) {
            return None;
        }
        let index = self.state.topics.iter().position(|topic| {
            topic.conversation_key == *key && !topic.deleted && !topic.superseded
        })?;
        self.follow(index, agent).ok()?;
        let mut update = update.clone();
        update.album_target = Some((agent.conversation_key.clone(), agent.process_key.clone()));
        Some(update)
    }

    /// Whether an earlier message to this chat is still being sent, for later
    /// ones to wait behind. One to an agent stopped since holds nothing back:
    /// what comes after the stop is not for that agent.
    pub(super) fn sending_ahead(&mut self, destination: &Destination) -> Result<Option<usize>> {
        self.sending_first(|send| send.update.destination == *destination)
    }

    /// The first send under way that is `ahead`, as [`Self::sending_ahead`].
    pub(super) fn sending_first(
        &mut self,
        ahead: impl Fn(&input::InFlightSend) -> bool,
    ) -> Result<Option<usize>> {
        for index in 0..self.sending.len() {
            let send = &self.sending[index];
            if !ahead(send) {
                continue;
            }
            let (key, sequence) = (send.key.clone(), send.update.sequence);
            let process = send.agent.process_key.clone();
            if send.after_stop() || !self.stopped(&process) {
                return Ok(Some(index));
            }
            // As this chat's own /stop does: its message still says how it went.
            for topic in &mut self.state.topics {
                if topic.conversation_key == key
                    && matches!(topic.pending, Some(Pending::Input { sequence: sent }) if sent == sequence)
                {
                    topic.pending = None;
                }
            }
            self.save()?;
        }
        Ok(None)
    }

    /// Every process input waits for in the conversation `key`, but not for
    /// input that already waits for its exit.
    fn waited_processes(&self, key: &str) -> Vec<String> {
        let held = self
            .held_prompts
            .get(key)
            .filter(|held| !held.after_exit)
            .map(|held| held.process_key.clone());
        let spoken = self
            .spoken
            .iter()
            .filter(|send| send.key == key)
            .map(|send| send.agent.1.clone());
        let sending = self
            .sending
            .iter()
            .filter(|send| send.key == key && !send.held.is_empty() && !send.after_stop())
            .map(|send| send.agent.process_key.clone());
        held.into_iter().chain(spoken).chain(sending).collect()
    }

    /// Applies a chat's new destination to all that waits in memory, the owner's
    /// messages and the buttons they may press: each is found by its chat.
    pub(super) fn move_waiting(&mut self, moved: impl Fn(&mut Destination)) {
        self.receipts.move_chats(&moved);
        let held = self
            .held_prompts
            .values_mut()
            .flat_map(|held| &mut held.updates);
        let spoken = self
            .spoken
            .iter_mut()
            .flat_map(|send| std::iter::once(&mut send.update).chain(&mut send.held));
        let sending = self
            .sending
            .iter_mut()
            .flat_map(|send| std::iter::once(&mut send.update).chain(&mut send.held));
        let stops = self.held_stops.values_mut().map(|stop| &mut stop.update);
        let retries = self.voice_retries.iter_mut().map(|retry| &mut retry.update);
        let first = self.initial_sessions.iter_mut();
        let first = first.map(|initial| &mut initial.update);
        let albums = self.albums.iter_mut().flat_map(|album| &mut album.members);
        let behind = self.deferred_inputs.iter_mut();
        let behind = behind.map(|input| &mut input.update);
        for update in held
            .chain(spoken)
            .chain(sending)
            .chain(stops)
            .chain(retries)
            .chain(first)
            .chain(albums)
            .chain(behind)
        {
            moved(&mut update.destination);
            for member in &mut update.album {
                moved(&mut member.destination);
            }
        }
        let retries = self.voice_retries.iter_mut();
        let deletions = self.delete_confirmations.values_mut();
        let left = self.untaken.values_mut();
        let wizard = self.session_wizard.iter_mut();
        for destination in retries
            .map(|retry| &mut retry.destination)
            .chain(deletions.map(|confirmation| &mut confirmation.destination))
            .chain(left.map(|left| &mut left.destination))
            .chain(wizard.map(|wizard| &mut wizard.destination))
            .chain(&mut self.recovered)
        {
            moved(destination);
        }
    }

    /// Drops all that waits in the conversation `key`, unsent, for a stop or
    /// deletion of its agent: also a voice note being transcribed. What the
    /// chat says of it, when anything waited. A send under way is not taken
    /// back; its receipt says how it went.
    pub(super) fn drop_waiting(&mut self, key: &str) -> Result<Option<String>> {
        let mut dropped: Vec<Incoming> = Vec::new();
        let mut index = 0;
        while index < self.spoken.len() {
            if self.spoken[index].key != key {
                index += 1;
                continue;
            }
            // Its transcription ends with it.
            let send = self.spoken.remove(index);
            if send.job.is_some() {
                self.state.spoken.retain(|receipt| {
                    receipt.destination != send.update.destination
                        || receipt.sequence != send.update.sequence
                });
                dropped.push(send.update);
            }
            dropped.extend(send.held);
        }
        for send in self.sending.iter_mut().filter(|send| send.key == key) {
            dropped.extend(send.held.drain(..));
            send.dropped = true;
        }
        let mut launches = false;
        if let Some(held) = self.held_prompts.remove(key) {
            launches = held.not_yet;
            dropped.extend(held.updates);
        }
        self.stop_owed(key);
        let saved = self.cancel_saved(key);
        self.dropped(key, &dropped, launches)?;
        Ok(dropped_line(dropped.len() + saved))
    }

    /// Drops what waited for the agent of the conversation `key` if a Stop
    /// ended it, from any chat or app, and says so.
    pub(super) fn end_waiting(&mut self, key: &str) -> Result<()> {
        let stopped = self
            .waited_processes(key)
            .iter()
            .any(|process| self.stopped(process));
        if !stopped {
            return Ok(());
        }
        let destination = self.waiting_destination(key);
        if let (Some(dropped), Some(destination)) = (self.drop_waiting(key)?, destination) {
            self.notice_unless_deleted(&destination, &format!("The agent was stopped. {dropped}"))?;
        }
        Ok(())
    }

    /// The conversation that input of the chat `destination` waits in.
    pub(super) fn waiting_at(&self, destination: &Destination) -> Option<String> {
        let at = |update: &Incoming| update.destination == *destination;
        let held = self
            .held_prompts
            .iter()
            .find(|(_, held)| (!held.after_exit || held.not_yet) && held.updates.iter().any(at))
            .map(|(key, _)| key);
        let spoken = self.spoken.iter().find(|send| at(&send.update));
        let sending = self.sending.iter().find(|send| at(&send.update));
        held.or(spoken.map(|send| &send.key))
            .or(sending.map(|send| &send.key))
            .cloned()
    }

    fn waiting_destination(&self, key: &str) -> Option<Destination> {
        let held = self
            .held_prompts
            .get(key)
            .and_then(|held| held.updates.front());
        let spoken = self.spoken.iter().find(|send| send.key == key);
        let sending = self.sending.iter().find(|send| send.key == key);
        held.or(spoken.map(|send| &send.update))
            .or(sending.map(|send| &send.update))
            .map(|update| update.destination.clone())
    }

    fn notice_unless_deleted(&mut self, destination: &Destination, text: &str) -> Result<()> {
        let deleted = self
            .state
            .topics
            .iter()
            .any(|topic| topic.deleted && topic.destination.as_ref() == Some(destination));
        if deleted {
            return Ok(());
        }
        self.notice(destination, text)
    }

    /// [`Self::end_waiting`] wherever the process waited for is being stopped
    /// or is no longer listed: before a tick's input, which then goes on.
    pub(super) fn settle_stops(&mut self, agents: &[Agent]) -> Result<()> {
        let mut keys: Vec<String> = self.held_prompts.keys().cloned().collect();
        keys.extend(self.spoken.iter().map(|send| send.key.clone()));
        keys.extend(self.sending.iter().map(|send| send.key.clone()));
        keys.sort();
        keys.dedup();
        let waited: Vec<String> = keys
            .iter()
            .flat_map(|key| self.waited_processes(key))
            .collect();
        self.outlived.retain(|process| waited.contains(process));
        for agent in agents.iter().filter(|agent| outlived_stop(agent)) {
            self.outlived.insert(agent.process_key.clone());
        }
        let mut result = Ok(());
        for key in keys {
            let runs = self.waited_processes(&key).iter().all(|process| {
                agents
                    .iter()
                    .any(|agent| agent.process_key == *process && !stopping(agent))
            });
            if !runs {
                result = result.and(self.end_waiting(&key));
            }
        }
        result
    }

    /// Input for an agent that a Stop or restart from elsewhere is ending: what
    /// `restores` its conversation waits for the exit, as after this chat's own
    /// `/stop`; anything else is refused, with why.
    pub(super) fn input_while_stopping(
        &mut self,
        update: &Incoming,
        agent: &Agent,
        restores: std::result::Result<(), &str>,
    ) -> Result<()> {
        if let Err(why) = restores {
            return self.rejected_input(
                update,
                Refusal::Stopping,
                &format!("The agent is still stopping. {why}"),
            );
        }
        self.hold_for_exit(update, &agent.conversation_key, &agent.process_key)
    }

    /// Holds a message until `process` has exited: then it restores the
    /// conversation.
    pub(super) fn hold_for_exit(
        &mut self,
        update: &Incoming,
        key: &str,
        process: &str,
    ) -> Result<()> {
        if !self.hold_input(update, key, process, "16 messages already wait for the agent to exit. This one was not sent or held; send it again once the agent has exited.")? {
            return Ok(());
        }
        if let Some(held) = self.held_prompts.get_mut(key) {
            held.after_exit = true;
        }
        if !self.show_held(update)? {
            self.notice(
                &update.destination,
                "Held: it goes to the agent once it has exited and its conversation is restored.",
            )?;
        }
        Ok(())
    }

    /// Holds `update`, of which nothing went, where `error` says that its agent can't take it yet
    /// and that this passes; false for any other error or input.
    pub(super) fn hold_not_yet(
        &mut self,
        update: &Incoming,
        error: &anyhow::Error,
    ) -> Result<bool> {
        let text = update.text.as_deref().unwrap_or_default();
        let index = self.state.topics.iter().position(|topic| {
            self.chat_of(topic, &update.destination)
                && topic.session_known
                && !topic.deleted
                && !topic.superseded
        });
        let (Some(why), Some(index)) = (passes(error), index) else {
            return Ok(false);
        };
        if !self.holds_behind_approval(index, update)
            || self.asks(update) != unlisted::Asks::Agent
            || commands::new_command(text)
        {
            return Ok(false);
        }
        let topic = &mut self.state.topics[index];
        let sent = Some(update.sequence);
        topic.pending.take_if(
            |pending| matches!(pending, Pending::Input { sequence } if Some(*sequence) == sent),
        );
        let (key, process) = (topic.conversation_key.clone(), topic.process_key.clone());
        let tried = self.retries(&key, update).then(|| self.retried[&key].1);
        if !self.hold_input(update, &key, &process, "16 messages already wait for the agent. This one was not sent or held; send it again once they went.")? {
            return Ok(true);
        }
        delivery_event(DeliveryEvent::Waits, update, Some(error));
        let ended = self.known_ended(index);
        let held = self.held_prompts.get_mut(&key).unwrap();
        held.after_exit = *held.wait.ended.get_or_insert(ended);
        held.not_yet = true;
        held.wait.stop_drops = true;
        held.wait.since.get_or_insert_with(Instant::now);
        held.wait.next_try = tried
            .filter(|times| *times > 0)
            .map(|times| Instant::now() + between_tries(self.retry_after, times));
        self.show_held(update)?;
        self.waits_for(&key, format!("Waiting: {why}"), true, false)?;
        self.show_why(&key, update);
        Ok(true)
    }

    /// Whether the agent of topic `index` is known to have ended, or to be ending.
    fn known_ended(&self, index: usize) -> bool {
        let topic = &self.state.topics[index];
        let gone = self.control.process_gone(&topic.process_key);
        topic.closed
            || matches!(topic.pending, Some(Pending::Terminate { .. }))
            || gone.gone
            || gone.ended.is_some()
    }

    /// A `/stop` for what waits here for an agent that isn't listed: it does not go. An agent that
    /// may run, or be starting, is not said to have ended. False where there is no such thing.
    pub(super) fn stop_not_yet(&mut self, index: usize, update: &Incoming) -> Result<bool> {
        let key = self.state.topics[index].conversation_key.clone();
        let held = self.held_prompts.get(&key).filter(|held| held.not_yet);
        let Some(ended) = held.map(|held| held.after_exit) else {
            return Ok(false);
        };
        if self.runs(&key) {
            return Ok(false);
        }
        let starts = matches!(
            self.state.topics[index].pending,
            Some(Pending::Resume { .. })
        );
        let dropped = self.drop_waiting(&key)?.unwrap_or_default();
        self.accept_input(update)?;
        let agent = match (starts, ended) {
            (true, _) => " Its agent may still be starting: send /stop again once it runs.",
            (false, true) => "",
            (false, false) => " The agent was not stopped, as Vendetta can't reach it now.",
        };
        self.notice(&update.destination, &format!("{dropped}{agent}"))?;
        Ok(true)
    }

    /// Whether an agent of the conversation `key` is listed.
    pub(super) fn runs(&mut self, key: &str) -> bool {
        let agents = self.discover();
        agents.is_ok_and(|agents| agents.iter().any(|agent| agent.conversation_key == key))
    }

    /// Tells a chat that marks no message, once, that what waits there for its agent still does.
    pub(super) fn say_not_yet(&mut self, key: &str) -> Result<()> {
        let held = self.held_prompts.get(key).filter(|held| held.not_yet);
        match held.and_then(|held| held.wait.why.clone()) {
            Some(why) => self.waits_for(key, why, true, false),
            None => Ok(()),
        }
    }

    /// Whether the message tried again now for `key` waited as long as one does for an agent that
    /// may never come.
    pub(super) fn waited_long(&self, key: &str) -> bool {
        let waited = self.waited.as_ref().filter(|(waited, _)| waited == key);
        waited
            .and_then(|(_, wait)| wait.since)
            .is_some_and(|since| since.elapsed() >= self.lost_wait)
    }

    /// What becomes of the input held in the conversation `key`, whose process
    /// is not the one agent `listed` there; `alone`, one agent runs it.
    fn lost(&mut self, key: &str, listed: Option<&Agent>, alone: bool) -> Lost {
        let held = &self.held_prompts[key];
        let (process, after_exit) = (held.process_key.clone(), held.after_exit);
        let not_yet = held.not_yet;
        let gone = self.control.process_gone(&process);
        if !after_exit && self.stopped(&process) {
            return Lost::Drop("The agent was stopped.");
        }
        if not_yet {
            let held = self.held_prompts.get_mut(key).unwrap();
            held.lost.get_or_insert_with(Instant::now);
            let later = (held.wait.next_try).is_some_and(|next| Instant::now() < next);
            // Stopped where only its history tells.
            if !later && !after_exit && listed.is_none() {
                let entry = self.exit_entry(key).ok().flatten();
                if entry.is_some_and(|entry| entry["closed"] == true) {
                    return Lost::Drop("The agent was stopped.");
                }
            }
            return match listed.filter(|_| alone) {
                Some(agent) => Lost::Moved(agent.process_key.clone()),
                None if later => Lost::Wait,
                None => Lost::Send,
            };
        }
        let restarted = gone.ended == Some(EndedBy::Restarted);
        let carried = after_exit || gone.ended.is_some_and(EndedBy::restart);
        let replaced = listed.filter(|agent| agent.process_key != process);
        if let Some(agent) = replaced.filter(|_| alone) {
            return if carried {
                Lost::Moved(agent.process_key.clone())
            } else {
                Lost::Drop(
                    "The agent that this waited for has exited, and another now runs its conversation.",
                )
            };
        }
        // A restart resumes the conversation itself: a second resume would compete.
        if gone.gone && listed.is_none() && !restarted {
            let first = self.held_prompts[key].updates.front();
            let sequence = first.map(|update| update.sequence);
            return if carried || sequence.is_some_and(|first| self.restores_once(key, first)) {
                Lost::Send
            } else {
                Lost::Drop("The agent exited before what waited here could go.")
            };
        }
        let held = self.held_prompts.get_mut(key).unwrap();
        if held.lost.get_or_insert_with(Instant::now).elapsed() < self.lost_wait {
            Lost::Wait
        } else if gone.gone {
            Lost::Send
        } else if listed.is_some() {
            Lost::Drop("More than one agent runs this conversation.")
        } else {
            Lost::Drop("The agent can no longer be found.")
        }
    }

    /// Whether the message `sequence`, which waited in the conversation `key`,
    /// restores it now that its agent exited by itself: once for each message,
    /// so one whose agent exits each time starts no more of them.
    fn restores_once(&mut self, key: &str, sequence: i64) -> bool {
        let known = self.state.topics.iter().position(|topic| {
            topic.conversation_key == key
                && !topic.deleted
                && !topic.superseded
                && topic.session_known
        });
        if known.is_none_or(|index| self.resume_held(index)) {
            return false;
        }
        self.restored.insert(key.to_owned(), sequence) != Some(sequence)
    }

    /// Settles the input held in the conversation `key` for a process that no
    /// longer takes it. True when a new process takes it from here.
    pub(super) fn settle_lost(
        &mut self,
        key: &str,
        listed: Option<&Agent>,
        alone: bool,
    ) -> Result<bool> {
        let index =
            self.state.topics.iter().position(|topic| {
                topic.conversation_key == key && !topic.deleted && !topic.superseded
            });
        let destination = self.waiting_destination(key);
        let bound = index.filter(|index| {
            let topic = &self.state.topics[*index];
            destination
                .as_ref()
                .is_some_and(|chat| self.chat_of(topic, chat))
        });
        let Some(index) = bound else {
            // Its chat was deleted, or is another conversation's now.
            let dropped = self.drop_waiting(key)?;
            if let (Some(dropped), Some(destination)) = (dropped, destination) {
                self.notice_unless_deleted(
                    &destination,
                    &format!(
                        "This chat no longer shows the conversation your input was for. {dropped}"
                    ),
                )?;
            }
            return Ok(false);
        };
        // Which worker to ask of its process is not known, or that one just started and may list it
        // yet: nothing goes to it before, and a try would use up the one that restores it.
        if listed.is_none()
            && (self.unnamed(index) || self.partial_listing || self.unknown_harness.contains(key))
        {
            return Ok(false);
        }
        match self.lost(key, listed, alone) {
            Lost::Wait => {
                self.say_not_yet(key)?;
                Ok(false)
            }
            Lost::Moved(process) => {
                let held = self.held_prompts.get_mut(key).unwrap();
                held.process_key = process;
                held.after_exit = false;
                if held.not_yet {
                    (held.wait.next_try, held.wait.ended) = (None, Some(false));
                }
                held.lost = None;
                Ok(true)
            }
            Lost::Send => {
                let held = &self.held_prompts[key];
                if held.not_yet {
                    let first = held.updates.front().context("Empty held prompt queue")?;
                    self.retry(key, &first.clone());
                } else {
                    // Not waited for again.
                    let topics = &self.state.topics;
                    self.restarts.retain(|process, _| {
                        topics.iter().any(|topic| topic.process_key == *process)
                    });
                    self.restarts
                        .insert(topics[index].process_key.clone(), None);
                    self.unblock_resume(index);
                    self.save()?;
                }
                // The chat takes no input while its last answer may or may not have come.
                if matches!(
                    self.state.topics[index].pending,
                    Some(Pending::Reply { .. })
                ) {
                    self.held_prompts.get_mut(key).unwrap().behind_last_answer = true;
                } else {
                    self.send_held(index, None)?;
                }
                Ok(false)
            }
            Lost::Drop(why) => {
                let destination = destination.context("Empty held prompt queue")?;
                if let Some(dropped) = self.drop_waiting(key)? {
                    self.notice(
                        &destination,
                        &format!("{why} {dropped} Send again what should still go."),
                    )?;
                }
                Ok(false)
            }
        }
    }

    /// The resumed process that topic `index` waits for takes nothing more: its
    /// first prompt, held here, was never submitted, so nothing is uncertain.
    fn unblock_resume(&mut self, index: usize) {
        let topic = &mut self.state.topics[index];
        if matches!(topic.pending, Some(Pending::Resume { .. })) {
            topic.pending = None;
        }
    }

    /// Whether topic `index` waits for a resumed agent whose first prompt is
    /// held here, so it was never submitted.
    pub(super) fn resume_held(&self, index: usize) -> bool {
        let topic = &self.state.topics[index];
        let Some(Pending::Resume { sequence, .. }) = topic.pending else {
            return false;
        };
        self.held_prompts
            .get(&topic.conversation_key)
            .is_some_and(|held| {
                held.updates
                    .iter()
                    .any(|update| update.sequence == sequence)
            })
    }

    /// The dropped inputs' records go, and each message shows it was cancelled. `launches`: whether
    /// a launch for them came is not known, so another beside it stays forbidden.
    pub(super) fn dropped(
        &mut self,
        key: &str,
        dropped: &[Incoming],
        launches: bool,
    ) -> Result<()> {
        if dropped.is_empty() {
            return Ok(());
        }
        for update in dropped {
            self.release_held_input(key, update.sequence);
            self.disown(update.sequence);
        }
        for topic in &mut self.state.topics {
            // A resume's first prompt that never went leaves nothing uncertain.
            if topic.conversation_key == key
                && !launches
                && matches!(topic.pending, Some(Pending::Resume { sequence, .. })
                    if dropped.iter().any(|update| update.sequence == sequence))
            {
                topic.pending = None;
            }
        }
        self.save()?;
        for update in dropped {
            if let Some(message) = update.message_id.as_deref() {
                self.end_held(
                    &update.destination,
                    message,
                    Some(crate::app_wire::Receipt::Cancelled),
                );
            }
        }
        Ok(())
    }
}
