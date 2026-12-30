//! Owner input that comes while the agents can't be listed, which passes by itself. It is not
//! taken: the router's offset stays before it, so a restart, or the router made anew once its
//! control connection ended, finds it again, once and in order. What was taken already (an
//! album, a voice note, what waited) is held as what else waits for its agent (`waiting.rs`).

use super::*;
use std::collections::BTreeMap;

const WHY: &str = "Waiting: Vendetta can't reach its agents this moment";

/// The agents could not be listed.
#[derive(Debug)]
pub(super) struct Unlisted;

impl std::fmt::Display for Unlisted {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Vendetta can't list its agents this moment")
    }
}

/// So an input could not be checked, and nothing of it was sent or refused.
#[derive(Debug)]
pub(super) struct Untaken;

impl std::fmt::Display for Untaken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("An input waits")
    }
}

pub(super) fn untaken(error: &anyhow::Error) -> bool {
    error.is::<Untaken>()
}

/// Where the router stood before it took an input.
pub(super) struct Before {
    offset: Option<i64>,
    history: Option<Vec<HistoryCursor>>,
}

/// An input that was read and not taken yet.
pub(super) struct Left {
    pub(super) destination: Destination,
    since: Instant,
    /// Its message shows that it waits.
    marked: bool,
    /// Its chat was told.
    told: bool,
}

/// Whom an input is for.
#[derive(PartialEq)]
pub(super) enum Asks {
    Agent,
    /// It stops the agent, and what was not sent yet.
    Stop,
    /// This chat itself.
    Other,
}

impl Router {
    /// Whether `error` says nothing of an input's agent: the agents could not be listed, or the
    /// router's connection ended, after which every call fails.
    pub(super) fn unlisted(&self, error: &anyhow::Error) -> bool {
        error.is::<Unlisted>() || self.control.closed()
    }

    pub(super) fn before(&self, update: &Incoming) -> Before {
        Before {
            offset: self.state.offset,
            history: update.history.is_some().then(|| self.state.history.clone()),
        }
    }

    /// Whether `update` is the owner's, from a chat of this router's, and carries anything.
    pub(super) fn owned(&self, update: &Incoming) -> bool {
        update.authorized
            && self.valid_incoming_destination(&update.destination)
            && (update.photo.is_some()
                || update.media_group_id.is_some()
                || update.document.is_some()
                || update.voice.is_some()
                || update.callback.is_some()
                || update.marks.is_some()
                || update
                    .text
                    .as_ref()
                    .is_some_and(|text| !text.trim().is_empty()))
    }

    /// Whether `update` was left before: the log and its chat have it.
    pub(super) fn was_left(&self, update: &Incoming) -> bool {
        self.untaken.contains_key(&update.sequence)
    }

    /// Whether input was read and left: it is there again at once.
    pub(crate) fn leaves_input(&self) -> bool {
        !self.untaken.is_empty()
    }

    /// Those of `updates` for an agent that a later Stop of the same chat takes back, by
    /// sequence; the last before each Stop with what the chat is told.
    pub(super) fn taken_back(&self, updates: &[Incoming]) -> BTreeMap<i64, Option<&'static str>> {
        let mut taken_back = BTreeMap::new();
        for (place, stop) in updates.iter().enumerate() {
            if !self.owned(stop) || self.asks(stop) != Asks::Stop {
                continue;
            }
            let before: Vec<i64> = updates[..place]
                .iter()
                .filter(|update| {
                    update.destination == stop.destination
                        && self.owned(update)
                        && self.asks(update) == Asks::Agent
                        && !self.collects(update)
                        && !taken_back.contains_key(&update.sequence)
                })
                .map(|update| update.sequence)
                .collect();
            let said = match before.len() {
                1 => "Stopped before it was sent.",
                _ => "Stopped before they were sent.",
            };
            let last = before.last().copied();
            taken_back.extend(
                before
                    .into_iter()
                    .map(|sequence| (sequence, (Some(sequence) == last).then_some(said))),
            );
        }
        taken_back
    }

    /// Whether `update` is a message for an agent: no button, answer or command of this chat.
    pub(super) fn is_for_agent(&self, update: &Incoming) -> bool {
        update.reply_to.is_none() && self.asks(update) == Asks::Agent
    }

    pub(super) fn asks(&self, update: &Incoming) -> Asks {
        if let Some(callback) = &update.callback {
            return match callback.data == crate::STOP_WAITING {
                true => Asks::Stop,
                false => Asks::Other,
            };
        }
        let text = update.text.as_deref().unwrap_or_default();
        match commands::parse(text, self.transport.bot_username()) {
            commands::Parsed::Plain => Asks::Agent,
            commands::Parsed::Slash { local, .. } => match local {
                None | Some("queue") => Asks::Agent,
                Some("stop") => Asks::Stop,
                Some(_) => Asks::Other,
            },
            _ => Asks::Other,
        }
    }

    /// Ends `update`, which a later Stop took back: it is not sent.
    pub(super) fn take_back(&mut self, update: &Incoming, said: Option<&str>) -> Result<()> {
        if !self.was_left(update) {
            delivery_event(DeliveryEvent::Received, update, None);
        }
        self.untaken.remove(&update.sequence);
        self.state.update = None;
        self.save()?;
        delivery_event(DeliveryEvent::TakenBack, update, None);
        if let Some(message) = update.message_id.as_deref() {
            let fate = Some(crate::app_wire::Receipt::Cancelled);
            self.end_held(&update.destination, message, fate);
        }
        said.map_or(Ok(()), |said| self.notice(&update.destination, said))
    }

    /// A Stop in the chat `destination`: what waits there for its agent is not sent, and the
    /// chat is told.
    pub(super) fn drop_waiting_at(&mut self, destination: &Destination) -> Result<()> {
        self.stop_owed_at(destination);
        if let Some(key) = self.waiting_at(destination)
            && let Some(dropped) = self.drop_waiting(&key)?
        {
            self.notice(destination, &dropped)?;
        }
        Ok(())
    }

    /// Leaves `update`, and with it `later`, all that came after, for a later tick, each shown
    /// as waiting.
    pub(super) fn leave(
        &mut self,
        update: &Incoming,
        before: Before,
        error: &anyhow::Error,
        later: &[Incoming],
    ) -> Result<()> {
        self.state.offset = before.offset;
        if let Some(history) = before.history {
            self.state.history = history;
        }
        self.state.update = None;
        self.save()?;
        self.active()?;
        // What was held before it may be sent before it is taken.
        if self.asks(update) == Asks::Stop {
            self.drop_waiting_at(&update.destination)?;
        }
        self.waits(update, error)?;
        for update in later {
            if update.callback.is_none() && self.owned(update) && !self.was_left(update) {
                delivery_event(DeliveryEvent::Received, update, None);
                self.waits(update, error)?;
            }
        }
        self.tell_left()
    }

    /// Shows, once, that `update` waits.
    fn waits(&mut self, update: &Incoming, error: &anyhow::Error) -> Result<()> {
        if self.was_left(update) {
            return Ok(());
        }
        delivery_event(DeliveryEvent::Waits, update, Some(error));
        let left = Left {
            destination: update.destination.clone(),
            since: Instant::now(),
            marked: false,
            told: update.callback.is_some(),
        };
        self.untaken.insert(update.sequence, left);
        let marked = self.show_unlisted(update)?;
        if let Some(left) = self.untaken.get_mut(&update.sequence) {
            left.marked = marked;
        }
        Ok(())
    }

    /// Tells each chat that marks no message, once, of a wait that lasts.
    fn tell_left(&mut self) -> Result<()> {
        let lasts = self.passing_wait;
        let due = |left: &Left| !left.marked && !left.told && left.since.elapsed() >= lasts;
        let mut chats: Vec<Destination> = Vec::new();
        for left in self.untaken.values().filter(|left| due(left)) {
            if !chats.contains(&left.destination) {
                chats.push(left.destination.clone());
            }
        }
        for chat in chats {
            let mut told = false;
            for left in self.untaken.values_mut() {
                if left.destination == chat {
                    told |= std::mem::replace(&mut left.told, true) && !left.marked;
                }
            }
            if !told {
                self.notice(&chat, &format!("{WHY}. What you sent goes once it can."))?;
            }
        }
        Ok(())
    }

    /// One left before was taken now: it waits no longer, unless for something else.
    pub(super) fn taken(&mut self, update: &Incoming) {
        if self.untaken.remove(&update.sequence).is_none() {
            return;
        }
        let mut topics = self.state.topics.iter();
        let topic = topics.find(|topic| topic.destination.as_ref() == Some(&update.destination));
        let key = topic.map(|topic| topic.conversation_key.clone());
        self.settle_held(&key.unwrap_or_default(), update);
    }

    /// Holds `update`, which was taken already, until its agent can be looked for again.
    pub(super) fn hold_unlisted(&mut self, update: &Incoming) -> Result<()> {
        // Held, it would go to the agent as a prompt.
        if self.asks(update) == Asks::Stop {
            self.drop_waiting_at(&update.destination)?;
            return self.rejected_input(
                update,
                Refusal::Preflight,
                "Vendetta can't reach its agents this moment, so the agent was not stopped. Send /stop again shortly.",
            );
        }
        let topic = self.state.topics.iter().find(|topic| {
            topic.destination.as_ref() == Some(&update.destination)
                && !topic.deleted
                && !topic.superseded
        });
        // Its agent is being launched for it: it waits for that one, never for another beside it.
        if topic.is_some_and(|topic| {
            matches!(topic.pending,
                Some(Pending::Resume { sequence, .. }) if sequence == update.sequence)
        }) {
            let starts = waiting::NotYet::because(targets::STARTING);
            return self.hold_not_yet(update, &starts).map(drop);
        }
        let Some((key, process)) =
            topic.map(|topic| (topic.conversation_key.clone(), topic.process_key.clone()))
        else {
            return self.rejected_input(
                update,
                Refusal::Preflight,
                "Vendetta can't reach its agents this moment. Your message was not sent; send it again shortly.",
            );
        };
        if self.hold_input(update, &key, &process, "16 messages already wait for the agent. This one was not sent or held; send it again once they went.")? {
            delivery_event(DeliveryEvent::Waits, update, None);
            self.show_held(update)?;
            self.show_unlisted(update)?;
        }
        Ok(())
    }

    fn show_unlisted(&mut self, update: &Incoming) -> Result<bool> {
        let shown = self.show_waiting(update)?;
        if shown && let Some(message) = update.message_id.as_deref() {
            let _ = self
                .effect()?
                .input_waits(&update.destination, message, WHY);
        }
        Ok(shown)
    }
}
