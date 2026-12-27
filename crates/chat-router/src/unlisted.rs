//! Owner input that comes while the agents can't be listed, which passes by itself. It is not
//! taken: the router's offset stays before it, so a restart, or the router made anew once its
//! control connection ended, finds it again, once and in order. What was taken already (an
//! album, a voice note, what waited) is held as what else waits for its agent (`waiting.rs`).

use super::*;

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

/// The first input not taken yet.
pub(super) struct Left {
    sequence: i64,
    since: Instant,
    told: bool,
}

impl Router {
    /// Whether `error` says nothing of an input's agent: the agents could not be listed, or the
    /// router's connection ended, after which every call fails.
    pub(super) fn unlisted(&self, error: &anyhow::Error) -> bool {
        error.is::<Unlisted>() || self.control.closed()
    }

    /// Whether `update` restores the conversation of topic `index`: that is under way, so it is
    /// not taken anew.
    pub(super) fn restores_for(&self, index: usize, update: &Incoming) -> bool {
        matches!(self.state.topics[index].pending,
            Some(Pending::Resume { sequence, .. }) if sequence == update.sequence)
    }

    pub(super) fn before(&self, update: &Incoming) -> Before {
        Before {
            offset: self.state.offset,
            history: update.history.is_some().then(|| self.state.history.clone()),
        }
    }

    /// Whether `update` was left before: the log and its chat have it.
    pub(super) fn was_left(&self, update: &Incoming) -> bool {
        let left = self.untaken.as_ref();
        left.is_some_and(|left| left.sequence == update.sequence)
    }

    /// Leaves `update`, and with it all that came after, for a later tick, shown as waiting.
    pub(super) fn leave(
        &mut self,
        update: &Incoming,
        before: Before,
        error: &anyhow::Error,
    ) -> Result<()> {
        self.state.offset = before.offset;
        if let Some(history) = before.history {
            self.state.history = history;
        }
        self.state.update = None;
        self.save()?;
        if !self.was_left(update) {
            delivery_event(DeliveryEvent::Waits, update, Some(error));
            self.untaken = Some(Left {
                sequence: update.sequence,
                since: Instant::now(),
                told: false,
            });
        }
        self.active()?;
        if let Some(message) = update.message_id.as_deref()
            && self.shows_held(&update.destination, message)
        {
            return Ok(());
        }
        if self.show_unlisted(update)? || update.callback.is_some() {
            return Ok(());
        }
        // A chat that marks no message is told once, of a wait that lasts.
        let lasts = self.passing_wait;
        let left = self.untaken.as_mut().context("No input was left")?;
        if left.told || left.since.elapsed() < lasts {
            return Ok(());
        }
        left.told = true;
        self.notice(
            &update.destination,
            &format!("{WHY}. Your message goes once it can."),
        )
    }

    /// One left before was taken now: it waits no longer, unless for something else.
    pub(super) fn taken(&mut self, update: &Incoming) {
        if !self.was_left(update) {
            return;
        }
        self.untaken = None;
        let mut topics = self.state.topics.iter();
        let topic = topics.find(|topic| topic.destination.as_ref() == Some(&update.destination));
        let key = topic.map(|topic| topic.conversation_key.clone());
        self.settle_held(&key.unwrap_or_default(), update);
    }

    /// Holds `update`, which was taken already, until its agent can be looked for again.
    pub(super) fn hold_unlisted(&mut self, update: &Incoming) -> Result<()> {
        let topic = self.state.topics.iter().find(|topic| {
            topic.destination.as_ref() == Some(&update.destination)
                && !topic.deleted
                && !topic.superseded
        });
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
