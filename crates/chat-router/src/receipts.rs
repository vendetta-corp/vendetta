//! Read receipts for the owner's prompts. The worker tracks what became of
//! each prompt it accepted (waiting, read, dropped); the router remembers which
//! owner message each one was, ids and no text, saved so that a restart follows
//! on, and hands each change to its transport once. A dropped prompt is never
//! sent again: the owner is told, and may.

use super::{AgentState, Capability, Incoming, Pending, Router};
use crate::app_wire::Receipt;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};
use vendetta_protocol::{Destination, InputBlockReason};

/// Owner prompts followed at once; the oldest past this is forgotten.
const MAX_TRACKED: usize = 256;
/// How long until a worker or sandbox that did not answer is asked again, when
/// nothing says sooner that it is back.
const ASK_AGAIN: std::time::Duration = std::time::Duration::from_secs(30);
pub const DROPPED: &str = "Not delivered: the agent dropped it. Send it again to retry.";

#[derive(Default)]
pub struct Receipts {
    /// Each waiting prompt by the worker's id: its owner message, the order
    /// it was sent in, and its delivery as last shown.
    tracked: HashMap<String, Tracked>,
    /// The owner messages this router shows waiting because it holds them
    /// itself: the worker has no prompt for them, so what ends the hold also
    /// ends their wait ([`Router::end_held`]).
    held: Vec<(Destination, String)>,
    /// Those of them that wait for a computer, and why, as they show it.
    away: HashMap<(Destination, String), &'static str>,
    /// The same of each chat that marks no message, told in a line of its own.
    away_chats: HashMap<Destination, &'static str>,
    sent: u64,
    /// The worker reported a change since the last read.
    #[cfg(feature = "testing")]
    pub due: bool,
    #[cfg(not(feature = "testing"))]
    pub(crate) due: bool,
    /// When a worker or sandbox last did not say what became of a prompt.
    unanswered: Option<Instant>,
}

struct Tracked {
    destination: Destination,
    message: String,
    sent: u64,
    /// It shows as waiting; not yet, for one a restart brought back.
    shown: bool,
    /// Cancel is offered on its owner message.
    cancellable: bool,
    /// Why it waits, saved, in the agent's worker; none once the agent has it.
    why: Option<InputBlockReason>,
    /// Since when its chat, which marks no message, was not told so; told once.
    untold: Option<Instant>,
    told: bool,
}

/// A waiting prompt as the state file keeps it, oldest first.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Followed {
    prompt: String,
    destination: Destination,
    message: String,
}

impl Followed {
    pub(super) fn destination(&self) -> &Destination {
        &self.destination
    }
}

impl Receipts {
    /// Follows on what `state` kept, but for a deleted chat's.
    pub(super) fn restored(state: &super::State) -> Self {
        let mut receipts = Self::default();
        for kept in state.waiting.iter().rev().take(MAX_TRACKED).rev() {
            let gone = state.topics.iter().any(|topic| {
                topic.deleted && topic.destination.as_ref() == Some(&kept.destination)
            });
            if gone {
                continue;
            }
            receipts.sent += 1;
            receipts.tracked.insert(
                kept.prompt.clone(),
                Tracked {
                    destination: kept.destination.clone(),
                    message: kept.message.clone(),
                    sent: receipts.sent,
                    shown: false,
                    cancellable: false,
                    why: None,
                    untold: None,
                    told: false,
                },
            );
        }
        receipts.due = !receipts.tracked.is_empty();
        receipts
    }

    /// Follows on what waits in chats whose destination changed.
    pub(super) fn move_chats(&mut self, moved: impl Fn(&mut Destination)) {
        for tracked in self.tracked.values_mut() {
            moved(&mut tracked.destination);
        }
        for (destination, _) in &mut self.held {
            moved(destination);
        }
        // Shown, or told, once more where the chat is now.
        self.away.clear();
        self.away_chats.clear();
    }

    /// The owner's message that waits as `prompt`.
    pub(super) fn followed_as(&self, prompt: &str) -> Option<(Destination, String)> {
        let tracked = self.tracked.get(prompt)?;
        Some((tracked.destination.clone(), tracked.message.clone()))
    }

    pub(super) fn follows(&self, message: &str) -> bool {
        self.tracked
            .values()
            .any(|tracked| tracked.message == message)
    }

    pub(super) fn order_of(&self, prompt: &str) -> u64 {
        self.tracked.get(prompt).map_or(0, |tracked| tracked.sent)
    }

    fn followed(&self) -> Vec<Followed> {
        let mut tracked: Vec<_> = self.tracked.iter().collect();
        tracked.sort_by_key(|(_, tracked)| tracked.sent);
        let followed = tracked.into_iter().map(|(prompt, tracked)| Followed {
            prompt: prompt.clone(),
            destination: tracked.destination.clone(),
            message: tracked.message.clone(),
        });
        followed.collect()
    }
}

#[derive(Deserialize)]
pub struct Listed {
    prompt: String,
    /// Absent for a prompt whose delivery the worker does not follow.
    #[serde(default)]
    delivery: Option<Receipt>,
    /// While it waits, the worker can still keep it from the agent.
    #[serde(default)]
    cancellable: bool,
    /// Why it waits, saved, in the worker.
    #[serde(default)]
    why: Option<InputBlockReason>,
    /// The recordings whose words it waits for.
    #[serde(default)]
    recordings: Vec<String>,
}

impl Listed {
    /// The recordings a waiting one lacks the words of.
    pub(super) fn lacks(&self) -> Option<(&str, &[String])> {
        (self.delivery == Some(Receipt::Waiting) && !self.recordings.is_empty())
            .then_some((&self.prompt, &self.recordings))
    }
}

#[derive(Deserialize)]
struct ListedOrigin {
    kind: String,
    #[serde(default)]
    conversation_key: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    via: Option<Value>,
}

impl ListedOrigin {
    /// Someone other than the owner; `None` for the owner, or a kind this
    /// router does not know.
    fn sender(&self) -> Option<crate::PromptOrigin> {
        use crate::app_wire::OriginKind;
        let kind = match self.kind.as_str() {
            "agent" => OriginKind::Agent,
            "worker" => OriginKind::Worker,
            "schedule" => OriginKind::Schedule,
            "dictation" => OriginKind::Dictation,
            "person" => OriginKind::Person,
            "plugin" => OriginKind::Plugin,
            _ => return None,
        };
        Some(crate::PromptOrigin {
            kind,
            name: self.name.clone().filter(|name| !name.trim().is_empty()),
            conversation_key: self.conversation_key.clone(),
            via: (kind == OriginKind::Person)
                .then(|| serde_json::from_value(self.via.clone()?).ok())
                .flatten(),
        })
    }
}

/// A history entry's origin, as the worker names it from the prompt's text.
pub(crate) fn history_origin<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<crate::PromptOrigin>, D::Error> {
    Ok(Option::<ListedOrigin>::deserialize(deserializer)?
        .as_ref()
        .and_then(ListedOrigin::sender))
}

/// Who a shared conversation's sender line names, as this person sees it:
/// another person, or one of this person's own agents; `None` for this
/// person's own prompt, which stays theirs.
fn line_origin(
    sender: vendetta_protocol::sharing::Sender,
    me: Option<&str>,
) -> Option<crate::PromptOrigin> {
    use crate::app_wire::{OriginKind, OriginVia, OriginViaKind};
    if me == Some(sender.name.as_str()) {
        return sender.agent.map(|agent| crate::PromptOrigin {
            kind: OriginKind::Agent,
            name: Some(agent),
            conversation_key: None,
            via: None,
        });
    }
    Some(crate::PromptOrigin {
        kind: OriginKind::Person,
        via: sender.agent.as_ref().map(|agent| OriginVia {
            kind: OriginViaKind::Agent,
            name: Some(agent.clone()),
        }),
        name: Some(sender.name),
        conversation_key: None,
    })
}

/// Takes the sender line off a prompt of a shared conversation, which people never see, and names
/// who sent it by that line, as the person called `me` sees it; whether it had one.
pub fn read_sender_line(entry: &mut crate::HistoryEntry, me: Option<&str>) -> bool {
    use crate::app_wire::OriginKind;
    let Some((sender, rest)) = vendetta_protocol::sharing::read_sender(&entry.text) else {
        return false;
    };
    let rest = rest.to_owned();
    let line = line_origin(sender, me);
    let known = entry.origin.take();
    entry.origin = match (known, line) {
        // One of the worker's own lines after it says who sent it.
        (Some(known), _) if matches!(known.kind, OriginKind::Worker | OriginKind::Schedule) => {
            Some(known)
        }
        (_, Some(line)) if line.kind == OriginKind::Person => Some(line),
        // It says more of what this person's own sent it, and nothing of another person.
        (Some(known), line) if known.kind == OriginKind::Person => line,
        (known, line) => known.or(line),
    };
    entry.text = rest;
    true
}

/// Why Cancel did nothing, by `cancel_prompt`'s `reason`.
pub(super) fn not_withdrawn(reason: &str) -> &'static str {
    match reason {
        "read" | "delivered" => "It already went to the agent.",
        "cancelled" => "It was already cancelled.",
        "dropped" => "It is not waiting any more: the agent dropped it.",
        "gone" => "The agent it waited for has ended.",
        "uncertain" => "It may already have reached the agent.",
        "not_cancellable" => "It waits in the agent's own input, and Vendetta can't take it back.",
        _ => "Vendetta no longer knows what became of it, so it could not cancel it.",
    }
}

/// What Cancel says of a message on its way to a computer that saves it.
const TAKEN_BACK: &str =
    "It is on its way to the agent's computer. Vendetta takes it back there as soon as it can.";
const CANCELS: &str = "Being cancelled, once the agent's computer answers";
/// Why a message waits on its way to such a computer.
pub(crate) const AWAY: &str = "Waiting: the agent's computer doesn't answer";
pub(crate) const FULL: &str = "Waiting: the disk of the agent's computer is full";

/// What Cancel says of a waiting message nothing here follows any more.
const LOST_TRACK: &str = "Vendetta no longer knows what became of this message, so it can't cancel it. It may still be delivered: check the chat before sending again.";

/// What a chat says of `count` messages that were waiting when their worker
/// forgot them.
fn unknown_fate(count: usize) -> String {
    let what = match count {
        1 => "a message that was waiting for the agent".to_owned(),
        _ => format!("{count} messages that were waiting for the agent"),
    };
    let it = if count == 1 { "It" } else { "They" };
    format!(
        "Vendetta no longer knows what became of {what}. {it} may still be delivered: check the chat before sending again."
    )
}

impl Router {
    /// Saves which prompts are followed, for a restart.
    fn keep_followed(&mut self) {
        self.state.waiting = self.receipts.followed();
        let _ = self.save();
    }

    /// Shows on the owner's message what it waits for in its agent's worker, or
    /// no longer.
    pub(super) fn show_saved_why(
        &mut self,
        destination: &Destination,
        message: &str,
        why: Option<InputBlockReason>,
    ) {
        let mut tracked = self.receipts.tracked.values_mut();
        let Some(tracked) = tracked
            .find(|tracked| tracked.destination == *destination && tracked.message == message)
            .filter(|tracked| tracked.why != why)
        else {
            return;
        };
        tracked.why = why;
        let topics = &self.state.topics;
        let topic = topics
            .iter()
            .find(|topic| topic.destination.as_ref() == Some(destination) && !topic.deleted);
        let provider = topic
            .map(|topic| topic.provider.clone())
            .unwrap_or_default();
        let name = self.harnesses().name(&provider).to_owned();
        let Some(transport) = self.effect_or_skip() else {
            return;
        };
        let marked = match why {
            Some(why) => {
                let why = format!("Waiting: {}", super::waiting::words(&name, Some(why)));
                transport.input_waits(destination, message, &why)
            }
            None => transport.input_delivery(destination, message, Some(Receipt::Waiting)),
        };
        let marked = marked.unwrap_or(true) || why.is_none();
        let mut tracked = self.receipts.tracked.values_mut();
        if let Some(tracked) = tracked
            .find(|tracked| tracked.destination == *destination && tracked.message == message)
        {
            tracked.untold =
                (!marked && !tracked.told).then(|| tracked.untold.unwrap_or_else(Instant::now));
        }
    }

    /// Tells each chat that marks no message, once, of one that waits for long.
    fn tell_saved_waits(&mut self) {
        let wait = self.passing_wait;
        let due = |tracked: &Tracked| tracked.untold.is_some_and(|since| since.elapsed() >= wait);
        let mut told = Vec::new();
        for tracked in self.receipts.tracked.values_mut() {
            if due(tracked) {
                (tracked.untold, tracked.told) = (None, true);
                told.extend(tracked.why.map(|why| (tracked.destination.clone(), why)));
            }
        }
        for (destination, why) in told {
            let topics = &self.state.topics;
            let topic = topics
                .iter()
                .find(|topic| topic.destination.as_ref() == Some(&destination) && !topic.deleted);
            let provider = topic.map(|topic| topic.provider.clone());
            let name = self
                .harnesses()
                .name(&provider.unwrap_or_default())
                .to_owned();
            let asks = matches!(
                why,
                InputBlockReason::Approval | InputBlockReason::QuestionPending
            );
            let ends = self.transport.capabilities().owner_chat && !asks;
            let why = format!("Waiting: {}", super::waiting::words(&name, Some(why)));
            let _ = self.notice(&destination, &super::waiting::wait_line(&why, 1, ends));
        }
    }

    /// How many of the owner's messages wait, saved, in the worker of the
    /// conversation `key`, for its agent to take them.
    pub(super) fn saved_waiting(&self, key: &str) -> usize {
        self.saved_prompts(key).len()
    }

    fn saved_prompts(&self, key: &str) -> Vec<String> {
        let topics = &self.state.topics;
        let Some(topic) = topics.iter().find(|topic| topic.conversation_key == key) else {
            return Vec::new();
        };
        // One that starts its agent again has no other reason to wait.
        let ended = topic.closed || matches!(topic.pending, Some(Pending::Terminate { .. }));
        let tracked = self.receipts.tracked.iter();
        let waits = tracked.filter(|(_, tracked)| {
            (tracked.why.is_some() || ended)
                && topic.destination.as_ref() == Some(&tracked.destination)
        });
        waits.map(|(prompt, _)| prompt.clone()).collect()
    }

    /// Takes back what waits, saved, for the agent of `key`: how many went.
    pub(super) fn cancel_saved(&mut self, key: &str) -> usize {
        let mut cancelled = 0;
        for prompt in self.saved_prompts(key) {
            let reply = self.call("cancel_prompt", json!({"prompt": prompt}));
            if !reply.is_ok_and(|reply| reply["cancelled"] == true) {
                self.receipts.due = true;
                continue;
            }
            cancelled += 1;
            if let Some(tracked) = self.receipts.tracked.remove(&prompt)
                && let Some(transport) = self.effect_or_skip()
            {
                let _ = transport.input_delivery(
                    &tracked.destination,
                    &tracked.message,
                    Some(Receipt::Cancelled),
                );
            }
        }
        if cancelled > 0 {
            self.keep_followed();
        }
        cancelled
    }

    /// Whether the owner's message is being sent, or is held as a resumed
    /// agent's first prompt: `cancel_held` leaves only those.
    fn on_its_way(&self, destination: &Destination, message: &str) -> bool {
        let at = |update: &Incoming| {
            update.destination == *destination && update.message_id.as_deref() == Some(message)
        };
        self.sending
            .iter()
            .any(|send| send.receiver.is_some() && at(&send.update))
            || self
                .held_prompts
                .values()
                .any(|held| held.updates.iter().any(at))
    }

    /// The worker's id of the prompt the owner's message holds, while it waits.
    pub(super) fn waiting_prompt(&self, destination: &Destination, message: &str) -> Option<&str> {
        self.receipts
            .tracked
            .iter()
            .find(|(_, tracked)| tracked.destination == *destination && tracked.message == message)
            .map(|(prompt, _)| prompt.as_str())
    }

    /// Send now on an owner's waiting message: its agent's running turn stops,
    /// and the prompts waiting for it go at once, as its next turn. Only for a
    /// prompt the worker took and the agent has not read, and a harness whose
    /// interrupt sends them (`delivers_now`); the rest of the chat's queue is
    /// untouched.
    pub(super) fn send_now(&mut self, update: &Incoming) -> Result<()> {
        let callback = update.callback.as_ref().context("Missing Send now press")?;
        let Some(prompt) = self
            .waiting_prompt(&update.destination, &callback.message_id)
            .map(str::to_owned)
        else {
            self.callback_refusal(
                update,
                "Vendetta isn't following that message in the agent's queue, so it can't send it sooner. If it still shows as queued, it may still be delivered.",
            );
            return Ok(());
        };
        let Some(index) = self.state.topics.iter().position(|topic| {
            topic.destination.as_ref() == Some(&update.destination) && !topic.deleted
        }) else {
            self.callback_refusal(update, "That chat has no agent now.");
            return Ok(());
        };
        let key = self.state.topics[index].conversation_key.clone();
        let agent = match self.target(&key, false) {
            Ok(agent) => agent,
            Err(_) => {
                self.callback_refusal(update, "The agent is not reachable. Nothing was sent.");
                return Ok(());
            }
        };
        if !self.has(agent.provider.as_str(), Capability::DeliversNow) {
            self.callback_refusal(
                update,
                "This agent takes it at its next step; it cannot be sent sooner.",
            );
            return Ok(());
        }
        if agent.state != AgentState::Running || agent.question_pending {
            self.callback_notice(
                update,
                "The agent is not mid-turn; your message goes as soon as it can.",
            );
            return Ok(());
        }
        // A new press supersedes an uncertain interrupt; its own replay never repeats it.
        let superseded = match self.state.topics[index].pending {
            None => true,
            Some(Pending::Interrupt { sequence }) => sequence != update.sequence,
            Some(_) => false,
        };
        if !superseded {
            self.callback_refusal(
                update,
                "An earlier action on this agent is unresolved. Nothing was sent.",
            );
            return Ok(());
        }
        match self.interrupt_turn(index, update.sequence, &agent, Some(&prompt)) {
            Ok(()) => self.callback_notice(update, "Stopping the turn: your message goes next."),
            // It joined the turn between the press and the interrupt: stopping
            // that turn would leave it unanswered.
            Err(error) if error.downcast_ref() == Some(&InputBlockReason::Taken) => self
                .callback_notice(
                    update,
                    "The agent already has your message in this turn; it goes on with it.",
                ),
            Err(error) if error.downcast_ref() == Some(&InputBlockReason::ReadAndStopped) => {
                self.callback_refusal(update, InputBlockReason::ReadAndStopped.message())
            }
            // An earlier one joined this turn: stopping it would leave that
            // one unanswered, so this one waits for the turn's end.
            Err(error) if error.downcast_ref() == Some(&InputBlockReason::AfterTurn) => self
                .callback_notice(
                    update,
                    "This turn already took an earlier message; this one goes when it ends.",
                ),
            Err(error) => self.callback_refusal(
                update,
                &match error.downcast_ref::<InputBlockReason>() {
                    Some(why) => {
                        format!("{} Your message still waits.", super::not_interrupted(*why))
                    }
                    None => {
                        "Vendetta could not confirm the turn stopped. Your message still waits."
                            .to_owned()
                    }
                },
            ),
        }
        Ok(())
    }

    /// Cancel on an owner's waiting message: one this router holds (behind a
    /// question, or a resumed agent's first prompt) leaves its queue; one the
    /// worker holds for its agent is withdrawn there. Never sent after; one
    /// the agent already has stays as it went.
    pub(super) fn cancel_waiting(&mut self, update: &Incoming) -> Result<()> {
        let callback = update.callback.as_ref().context("Missing Cancel press")?;
        let message = callback.message_id.clone();
        if self.cancel_held(&update.destination, &message)? {
            self.end_held(&update.destination, &message, Some(Receipt::Cancelled));
            self.callback_notice(update, "Cancelled. It will not be sent.");
            return Ok(());
        }
        let Some(prompt) = self
            .waiting_prompt(&update.destination, &message)
            .map(str::to_owned)
        else {
            if self.cancel_sending(&update.destination, &message)?
                || self.cancel_owed(&update.destination, &message)?
            {
                if self.shows_held(&update.destination, &message) {
                    let _ = self
                        .effect()?
                        .input_waits(&update.destination, &message, CANCELS);
                }
                self.callback_notice(update, TAKEN_BACK);
                return Ok(());
            }
            if self.on_its_way(&update.destination, &message) {
                self.callback_notice(
                    update,
                    "It is on its way to the agent, so Vendetta can't take it back.",
                );
                return Ok(());
            }
            // Nothing would ever settle it: it stops waiting here.
            let waited = self
                .effect()?
                .input_delivery(&update.destination, &message, None)
                .unwrap_or(false);
            let why = if waited {
                LOST_TRACK
            } else {
                "That message is no longer waiting."
            };
            self.callback_notice(update, why);
            return Ok(());
        };
        match self.call("cancel_prompt", json!({"prompt": prompt})) {
            Ok(reply) if reply["cancelled"] == true => {
                self.receipts.tracked.remove(&prompt);
                self.keep_followed();
                let _ = self.effect()?.input_delivery(
                    &update.destination,
                    &message,
                    Some(Receipt::Cancelled),
                );
                self.callback_notice(update, "Cancelled. It will not be sent.");
            }
            Ok(reply) => {
                // Its fate shows as the worker reports it.
                self.receipts.due = true;
                self.callback_notice(
                    update,
                    not_withdrawn(reply["reason"].as_str().unwrap_or_default()),
                );
            }
            Err(_) => {
                self.receipts.due = true;
                self.callback_notice(
                    update,
                    "Vendetta could not cancel it. It shows here if it still goes.",
                );
            }
        }
        Ok(())
    }

    /// Shows an owner's message waiting while this router holds it, with
    /// Cancel; whether its chat can show that.
    pub(super) fn show_held(&mut self, update: &Incoming) -> Result<bool> {
        let shown = self.show_waiting(update)?;
        if let Some(message) = update.message_id.as_deref() {
            let _ = self
                .effect()?
                .input_cancellable(&update.destination, message);
        }
        Ok(shown)
    }

    /// [`Self::show_held`] without Cancel.
    pub(super) fn show_waiting(&mut self, update: &Incoming) -> Result<bool> {
        let Some(message) = update.message_id.as_deref() else {
            return Ok(false);
        };
        self.show_waits_at(&update.destination, message)
    }

    fn show_waits_at(&mut self, destination: &Destination, message: &str) -> Result<bool> {
        let shown = self
            .effect()?
            .input_delivery(destination, message, Some(Receipt::Waiting))
            .unwrap_or(false);
        let held = (destination.clone(), message.to_owned());
        if shown && !self.receipts.held.contains(&held) {
            self.receipts.held.push(held);
        }
        Ok(shown)
    }

    /// Shows on the owner's message `why` it waits for its agent's computer, with
    /// Cancel; a chat that marks no message is told once.
    pub(super) fn show_away(
        &mut self,
        destination: &Destination,
        message: &str,
        why: &'static str,
    ) -> Result<()> {
        let cancelled = self.is_cancelled(destination, message);
        let why = if cancelled { CANCELS } else { why };
        let one = (destination.clone(), message.to_owned());
        if self.receipts.away.get(&one) == Some(&why)
            || self.receipts.away_chats.get(destination) == Some(&why)
        {
            return Ok(());
        }
        if (self.shows_held(destination, message) || self.show_waits_at(destination, message)?)
            && self.effect()?.input_waits(destination, message, why)?
        {
            let _ = self.effect()?.input_cancellable(destination, message);
            self.receipts.away.insert(one, why);
            return Ok(());
        }
        self.receipts.away_chats.insert(destination.clone(), why);
        let owner_chat = self.transport.capabilities().owner_chat;
        let line = super::waiting::wait_line(why, 1, owner_chat);
        let _ = self.notice(destination, &line);
        Ok(())
    }

    /// Ends the wait [`Self::show_held`] showed on a message this router no
    /// longer holds: `fate` where it never goes, `None` where it went and
    /// nothing says when it is read, or its refusal says the rest.
    pub(super) fn end_held(
        &mut self,
        destination: &Destination,
        message: &str,
        fate: Option<Receipt>,
    ) {
        let shown = self.forget_held(destination, message);
        if (shown || fate.is_some()) && self.commit_or_skip() {
            let _ = self
                .transport
                .unrecorded()
                .input_delivery(destination, message, fate);
        }
    }

    /// After a held message was handed over: neither held again, nor on its way
    /// or behind a send that is, it is settled, so it waits no longer. One on
    /// its way, or behind it, settles with its own receipt.
    pub(super) fn settle_held(&mut self, key: &str, update: &Incoming) {
        let again = self.held_prompts.get(key).is_some_and(|held| {
            held.updates
                .iter()
                .any(|held| held.sequence == update.sequence)
        });
        if !again
            && !self.in_flight(update.sequence)
            && let Some(message) = update.message_id.as_deref()
        {
            self.end_held(&update.destination, message, None);
        }
    }

    /// Whether the owner's message shows that it waits here.
    pub(super) fn shows_held(&self, destination: &Destination, message: &str) -> bool {
        let mut held = self.receipts.held.iter();
        held.any(|(to, id)| to == destination && id == message)
    }

    fn forget_held(&mut self, destination: &Destination, message: &str) -> bool {
        self.receipts.away_chats.remove(destination);
        self.receipts
            .away
            .remove(&(destination.clone(), message.to_owned()));
        let before = self.receipts.held.len();
        self.receipts
            .held
            .retain(|(to, id)| !(to == destination && id == message));
        self.receipts.held.len() != before
    }

    /// Follows an accepted prompt whose receipt names it, showing its first
    /// delivery on the owner's message. One it does not name has no read to
    /// show, so it waits no longer.
    pub(super) fn follow_prompt(
        &mut self,
        destination: &Destination,
        message: &str,
        receipt: &Value,
    ) {
        let (Some(prompt), Ok(delivery)) = (
            receipt["prompt"].as_str(),
            serde_json::from_value::<Receipt>(receipt["delivery"].clone()),
        ) else {
            self.end_held(destination, message, None);
            return;
        };
        self.forget_held(destination, message);
        if self.commit_or_skip() {
            let _ =
                self.transport
                    .unrecorded()
                    .input_delivery(destination, message, Some(delivery));
        }
        if delivery != Receipt::Waiting {
            return;
        }
        if self.receipts.tracked.len() >= MAX_TRACKED
            && let Some(oldest) = self
                .receipts
                .tracked
                .iter()
                // One without its words needs this router.
                .filter(|(prompt, _)| !self.hearing.has(prompt))
                .min_by_key(|(_, tracked)| tracked.sent)
                .map(|(prompt, _)| prompt.clone())
            && let Some(oldest) = self.receipts.tracked.remove(&oldest)
            && self.commit_or_skip()
        {
            // Nothing says its fate any more: unknown, not waiting.
            let _ = self.transport.unrecorded().input_delivery(
                &oldest.destination,
                &oldest.message,
                None,
            );
        }
        self.receipts.sent += 1;
        self.receipts.tracked.insert(
            prompt.to_owned(),
            Tracked {
                destination: destination.clone(),
                message: message.to_owned(),
                sent: self.receipts.sent,
                shown: true,
                cancellable: false,
                why: None,
                untold: None,
                told: false,
            },
        );
        self.keep_followed();
        // It may have been read before this router followed it.
        self.receipts.due = true;
    }

    /// Rereads the prompts followed after a worker reports a change and shows
    /// each waiting prompt's fate once. A prompt no longer listed (its worker
    /// restarted) reads unknown, never read, and its chat says so; one whose
    /// worker did not answer waits on. A dropped one is marked on the owner's message; a transport
    /// that shows no delivery says so in its chat instead. A failed read is
    /// retried on the next tick; a display never is.
    pub(super) fn deliver_receipts(&mut self) {
        self.tell_saved_waits();
        let again = self
            .receipts
            .unanswered
            .is_some_and(|at| at.elapsed() >= vendetta_protocol::deadline("ASK_AGAIN", ASK_AGAIN));
        if self.receipts.tracked.is_empty() || !(self.receipts.due || again) {
            return;
        }
        self.receipts.due = false;
        self.receipts.unanswered = None;
        let followed: Vec<&String> = self.receipts.tracked.keys().collect();
        let asked = json!({"prompts": followed});
        let answer = self.call("prompts", asked).and_then(|value| {
            Ok((
                serde_json::from_value::<Vec<Listed>>(value["prompts"].clone())?,
                serde_json::from_value::<Option<HashSet<String>>>(value["unanswered"].clone())?,
            ))
        });
        let (listed, unanswered) = match answer {
            Ok((listed, unanswered)) => (listed, unanswered.unwrap_or_default()),
            Err(_) => {
                self.receipts.due = true;
                return;
            }
        };
        if !unanswered.is_empty() {
            self.receipts.unanswered = Some(Instant::now());
        }
        self.hearing.follow(listed.iter(), &unanswered);
        let deliveries: HashMap<&str, Receipt> = listed
            .iter()
            .filter_map(|listed| Some((listed.prompt.as_str(), listed.delivery?)))
            .collect();
        // One a restart brought back shows as waiting again.
        let back: Vec<String> = self
            .receipts
            .tracked
            .iter()
            .filter(|(prompt, tracked)| {
                !tracked.shown
                    && (unanswered.contains(*prompt)
                        || deliveries.get(prompt.as_str()) == Some(&Receipt::Waiting))
            })
            .map(|(prompt, _)| prompt.clone())
            .collect();
        for prompt in back {
            if self.commit_or_skip()
                && let Some(tracked) = self.receipts.tracked.get_mut(&prompt)
            {
                tracked.shown = true;
                let _ = self.transport.unrecorded().input_delivery(
                    &tracked.destination,
                    &tracked.message,
                    Some(Receipt::Waiting),
                );
            }
        }
        // Cancel goes on each waiting one the worker can still keep from its agent.
        for listed in listed
            .iter()
            .filter(|listed| listed.cancellable && listed.delivery == Some(Receipt::Waiting))
        {
            if self
                .receipts
                .tracked
                .get(&listed.prompt)
                .is_some_and(|tracked| !tracked.cancellable)
                && self.commit_or_skip()
                && let Some(tracked) = self.receipts.tracked.get_mut(&listed.prompt)
            {
                tracked.cancellable = self
                    .transport
                    .unrecorded()
                    .input_cancellable(&tracked.destination, &tracked.message)
                    .unwrap_or(false);
            }
        }
        let waits: Vec<_> = listed
            .iter()
            .filter(|listed| listed.delivery == Some(Receipt::Waiting))
            .filter_map(|listed| {
                let tracked = self.receipts.tracked.get(&listed.prompt)?;
                (tracked.why != listed.why).then(|| {
                    let to = (tracked.destination.clone(), tracked.message.clone());
                    (to, listed.why)
                })
            })
            .collect();
        for ((destination, message), why) in waits {
            self.show_saved_why(&destination, &message, why);
        }
        let mut settled: Vec<(u64, String, Option<Receipt>)> = self
            .receipts
            .tracked
            .iter()
            .filter(|(prompt, _)| !unanswered.contains(*prompt))
            .filter_map(|(prompt, tracked)| match deliveries.get(prompt.as_str()) {
                Some(Receipt::Waiting) => None,
                delivery => Some((tracked.sent, prompt.clone(), delivery.copied())),
            })
            .collect();
        if settled.is_empty() {
            return;
        }
        settled.sort_by_key(|(sent, _, _)| *sent);
        let settled: Vec<(Tracked, Option<Receipt>)> = settled
            .into_iter()
            .filter_map(|(_, prompt, delivery)| {
                Some((self.receipts.tracked.remove(&prompt)?, delivery))
            })
            .collect();
        self.keep_followed();
        // The chats that showed one waiting whose fate nobody knows, and how many.
        let mut unknown: Vec<(Destination, usize)> = Vec::new();
        for (tracked, delivery) in settled {
            let shown = self.commit_or_skip()
                && self
                    .transport
                    .unrecorded()
                    .input_delivery(&tracked.destination, &tracked.message, delivery)
                    .unwrap_or(false);
            if delivery == Some(Receipt::Dropped) && !shown {
                if self.transport.capabilities().owner_chat && self.commit_or_skip() {
                    let _ = self.transport.unrecorded().acknowledge_input(
                        &tracked.destination,
                        &tracked.message,
                        crate::InputOutcome::Rejected,
                    );
                }
                let _ = self.notice(&tracked.destination, DROPPED);
            }
            if delivery.is_none() && shown {
                match unknown
                    .iter_mut()
                    .find(|(to, _)| *to == tracked.destination)
                {
                    Some((_, count)) => *count += 1,
                    None => unknown.push((tracked.destination, 1)),
                }
            }
        }
        for (destination, count) in unknown {
            let _ = self.notice(&destination, &unknown_fate(count));
        }
    }
}

#[cfg(test)]
mod line_tests {
    use super::*;
    use crate::app_wire::{OriginKind, OriginViaKind};
    use vendetta_protocol::rpc::conversation::Origin;
    use vendetta_protocol::sharing::{Sender, read_sender, with_sender};

    #[test]
    fn a_sender_line_names_another_person_or_one_of_this_persons_agents() {
        let ana = Sender {
            name: "Ana".into(),
            agent: None,
        };
        let prompt = with_sender(&ana, &Origin::owner(), "Buy milk").unwrap();
        let (sender, rest) = read_sender(&prompt).unwrap();
        assert_eq!(rest, "Buy milk");
        // To Georgi, Ana's prompt is hers: a card with her name.
        let origin = line_origin(sender.clone(), Some("Georgi")).unwrap();
        assert_eq!(origin.kind, OriginKind::Person);
        assert_eq!(origin.name.as_deref(), Some("Ana"));
        assert!(origin.via.is_none());
        // To Ana, it is her own: a bubble.
        assert!(line_origin(sender, Some("Ana")).is_none());
        let via = Sender {
            name: "Ana".into(),
            agent: Some("Shopper".into()),
        };
        let origin = line_origin(via.clone(), Some("Georgi")).unwrap();
        assert_eq!(origin.via.unwrap().kind, OriginViaKind::Agent);
        // Ana's own agent's prompt, to her: that agent's card.
        let own = line_origin(via, Some("Ana")).unwrap();
        assert_eq!(
            (own.kind, own.name.as_deref()),
            (OriginKind::Agent, Some("Shopper"))
        );
        // Only the first line names a sender.
        assert!(read_sender("Buy milk\nVendetta: from \"Ana\".").is_none());
    }
}
