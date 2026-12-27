//! Input outcome receipts, preflight guards, and unconfirmed-delivery release.

use super::super::*;
use super::{PreflightRefused, UNCONFIRMED};

impl Router {
    /// Whether a file this router writes cannot reach `agent`: another
    /// worker of the coordinator runs it, or this router runs away from
    /// the worker it calls (the coordinator's app).
    pub(in super::super) fn files_unreachable(&self, agent: &Agent) -> bool {
        agent.worker.is_some() || self.transport.capabilities().away_from_worker
    }

    /// Whether an attachment may still go to `current`; false when it waits
    /// behind an approval opened meanwhile, to be fetched again once it goes.
    pub(in super::super) fn attachments_go(
        &mut self,
        update: &Incoming,
        current: &Agent,
        index: usize,
        master: bool,
    ) -> Result<bool> {
        if !master && self.goes_saved(update, current) {
            self.active()?;
            return Ok(true);
        }
        if let Ok(fresh) = self.target(&current.conversation_key, master)
            && fresh.id == current.id
            && fresh.process_key == current.process_key
        {
            self.active()?;
            if self.hold_behind_state(index, update, &fresh)? {
                return Ok(false);
            }
        }
        let validated = self.validate_attachment_target(update, current, master);
        self.input_preflight(update, validated)?;
        Ok(true)
    }

    fn validate_attachment_target(
        &mut self,
        update: &Incoming,
        expected: &Agent,
        master: bool,
    ) -> Result<()> {
        self.active()?;
        ensure!(update.authorized, "Unauthorized attachment input");
        let fresh = self.target(&expected.conversation_key, master)?;
        ensure!(
            fresh.id == expected.id
                && fresh.process_key == expected.process_key
                && fresh.conversation_key == expected.conversation_key
                && !fresh.question_pending
                && matches!(
                    fresh.state,
                    AgentState::Idle | AgentState::Input | AgentState::Running
                ),
            "Agent changed or input is blocked; no attachments were submitted"
        );
        ensure!(
            self.question_state(&fresh)?.question.is_none() || self.goes_past_card(&fresh, update),
            "A structured question is active; no attachments were submitted"
        );
        Ok(())
    }

    #[track_caller]
    pub(in super::super) fn accept_input(&mut self, update: &Incoming) -> Result<()> {
        delivery_event(DeliveryEvent::Accepted, update, None);
        self.input_outcome(update, InputOutcome::Accepted)
    }

    /// Refuses owner input; the delivery log names `reason` and the line
    /// that refused it.
    #[track_caller]
    pub(in super::super) fn refuse_input(
        &mut self,
        update: &Incoming,
        reason: Refusal,
    ) -> Result<()> {
        super::super::delivery_diagnostics::refused(update, reason, None);
        self.input_outcome(update, InputOutcome::Rejected)
    }

    /// A notice of ours no one confirmed holds up nothing of the owner's: their
    /// input, and what is said of it, goes on as if that notice had arrived. An
    /// open question without its card is shown: input may wait for its answer.
    pub(in super::super) fn let_through(&mut self, destination: &Destination) -> Result<()> {
        if !self.notice_pending(destination) {
            return Ok(());
        }
        self.state
            .notices
            .retain(|notice| notice.destination != *destination);
        let cardless = self.state.topics.iter().find(|topic| {
            topic.destination.as_ref() == Some(destination)
                && topic.question_pending
                && topic.question_menus.is_empty()
        });
        if let Some(topic) = cardless {
            self.unannounced.insert(topic.conversation_key.clone());
        }
        self.save()
    }

    fn input_outcome(&mut self, update: &Incoming, outcome: InputOutcome) -> Result<()> {
        self.refused = None;
        self.let_through(&update.destination)?;
        if outcome == InputOutcome::Accepted {
            // Retire interruption metadata in the same durable commit as the new
            // owner's accepted retry, never on rejection or uncertain submission.
            self.retire_lost_inputs(&update.destination);
            self.start_progress_below(update);
        }
        if !self.transport.capabilities().owner_chat {
            return self.save();
        }
        // The outcome is final even if displaying it fails. Commit consumption
        // before the single best-effort reaction; neither operation is replayed.
        self.state.update = None;
        self.save()?;
        // Refused after it was held: it waits no longer.
        if outcome == InputOutcome::Rejected
            && let Some(message) = update.message_id.as_deref()
        {
            self.end_held(&update.destination, message, None);
        }
        let text = update.text.as_deref().unwrap_or_default();
        let input = outcome == InputOutcome::Accepted
            || match commands::parse(text, self.transport.bot_username()) {
                commands::Parsed::Plain
                | commands::Parsed::Slash {
                    local: None | Some("queue"),
                    ..
                } => true,
                // Invalid local commands are controls except /queue's missing prompt.
                // Parsed::Invalid already excludes commands addressed to another bot.
                commands::Parsed::Invalid(_) => matches!(
                    text.split_whitespace()
                        .next()
                        .and_then(|token| token.split('@').next()),
                    Some("/queue" | "/q")
                ),
                _ => false,
            };
        if update.authorized
            && update.callback.is_none()
            && input
            && let Some(message_id) = update.message_id.as_deref()
            && self.active().is_ok()
        {
            match self
                .effect()?
                .acknowledge_input(&update.destination, message_id, outcome)
            {
                Err(error) => delivery_event(DeliveryEvent::ReactionFailed, update, Some(&error)),
                // Shown refused: what this step tells the chat next is why.
                Ok(())
                    if outcome == InputOutcome::Rejected
                        && self.transport.capabilities().explains_rejections =>
                {
                    self.refused = Some((update.destination.clone(), message_id.to_owned()));
                }
                Ok(()) => {}
            }
        }
        for member in &update.album {
            if let Some(message_id) = member.message_id.as_deref() {
                self.active()?;
                if let Err(error) =
                    self.effect()?
                        .acknowledge_input(&update.destination, message_id, outcome)
                {
                    delivery_event(DeliveryEvent::ReactionFailed, member, Some(&error));
                }
            }
        }
        Ok(())
    }

    /// Settles this update's prompt delivery, which could not be confirmed:
    /// never resent, its message marked and told so plainly, and its chat free
    /// for the next one at once. False when the update left none.
    pub(in super::super) fn release_unconfirmed(
        &mut self,
        update: &Incoming,
        error: &anyhow::Error,
    ) -> Result<bool> {
        let Some(index) = self.state.topics.iter().position(|topic| {
            topic.destination.as_ref() == Some(&update.destination)
                && matches!(topic.pending, Some(Pending::Input { sequence }) if sequence == update.sequence)
        }) else {
            return Ok(false);
        };
        delivery_event(DeliveryEvent::Unconfirmed, update, Some(error));
        recovery::release_input(&mut self.state, index)?;
        // Consumed with the release: never replayed.
        self.input_outcome(update, InputOutcome::Rejected)?;
        self.notice(&update.destination, UNCONFIRMED)?;
        Ok(true)
    }

    /// [`Self::release_unconfirmed`] for a send whose fence a stop took: only
    /// its message and, unless its chat is `deleted`, the chat say it.
    pub(in super::super) fn settle_unconfirmed(
        &mut self,
        update: &Incoming,
        error: &anyhow::Error,
        deleted: bool,
    ) -> Result<()> {
        delivery_event(DeliveryEvent::Unconfirmed, update, Some(error));
        self.input_outcome(update, InputOutcome::Rejected)?;
        if deleted {
            return Ok(());
        }
        self.notice(&update.destination, UNCONFIRMED)
    }

    /// Settles a prompt delivery an earlier update left unconfirmed (a restart
    /// while it was sent): it never holds the chat's next message.
    pub(in super::super) fn release_earlier_input(
        &mut self,
        index: usize,
        sequence: i64,
    ) -> Result<()> {
        if matches!(
            self.state.topics[index].pending,
            Some(Pending::Input { sequence: earlier })
                if earlier != sequence && !self.sending_pending_sequence(earlier)
        ) {
            recovery::release_input(&mut self.state, index)?;
            self.save()?;
        }
        Ok(())
    }

    /// Settles an input whose failure leaves nothing uncertain to look into, and
    /// tells the owner; false for any other.
    pub(in super::super) fn release_known(
        &mut self,
        update: &Incoming,
        error: &anyhow::Error,
    ) -> Result<bool> {
        // A sandbox refusal reached nothing: what this update claimed is
        // released, and the owner reads why.
        if sandboxes::refused(error).is_some() {
            self.release_refused(update, error)?;
            return Ok(true);
        }
        // A prompt sent whose delivery could not be confirmed: its message
        // says so, and the chat takes the next one at once.
        if self.release_unconfirmed(update, error)? {
            return Ok(true);
        }
        // Refused before anything was sent: one agent that cannot be checked
        // never stops the others.
        if !super::preflight_refused(error) {
            return Ok(false);
        }
        let is_full = |cause: &(dyn std::error::Error + 'static)| {
            let kind = cause.downcast_ref().map(std::io::Error::kind);
            kind == Some(std::io::ErrorKind::StorageFull)
        };
        let cause = match error.chain().any(is_full) {
            true => Some("the disk is full".to_owned()),
            false => error.chain().nth(1).map(ToString::to_string),
        };
        let _ = self.notice(
            &update.destination,
            &match cause {
                Some(cause) => format!("Nothing was sent: {cause}. Try again."),
                None => "Nothing was sent. Try again.".to_owned(),
            },
        );
        Ok(true)
    }

    /// Releases the operation this update claimed before the worker refused
    /// it for a project sandbox, and tells the owner the worker's reason.
    pub(in super::super) fn release_refused(
        &mut self,
        update: &Incoming,
        error: &anyhow::Error,
    ) -> Result<()> {
        let mut input = false;
        for topic in &mut self.state.topics {
            if topic.destination.as_ref() != Some(&update.destination) {
                continue;
            }
            match topic.pending {
                Some(Pending::Input { sequence }) if sequence == update.sequence => input = true,
                Some(Pending::Interrupt { sequence } | Pending::Terminate { sequence, .. })
                    if sequence == update.sequence => {}
                _ => continue,
            }
            topic.pending = None;
        }
        if input {
            self.refuse_input(update, Refusal::SandboxRefused)?;
        }
        self.save()?;
        let why = sandboxes::refused(error).map_or_else(|| error.to_string(), ToString::to_string);
        self.notice(&update.destination, &format!("Nothing was sent. {why}"))
    }

    #[track_caller]
    pub(in super::super) fn rejected_input(
        &mut self,
        update: &Incoming,
        reason: Refusal,
        message: &str,
    ) -> Result<()> {
        self.refuse_input(update, reason)?;
        self.notice(&update.destination, message)
    }

    /// [`Self::rejected_input`] for an `error`, whose cause the delivery log names.
    #[track_caller]
    pub(in super::super) fn rejected_by(
        &mut self,
        update: &Incoming,
        reason: Refusal,
        error: &anyhow::Error,
        message: &str,
    ) -> Result<()> {
        super::super::delivery_diagnostics::refused(update, reason, Some(error));
        self.input_outcome(update, InputOutcome::Rejected)?;
        self.notice(&update.destination, message)
    }

    // Only use before dispatching this owner input. A failed read/download is
    // not evidence about earlier mutations; their durable checkpoints stay intact.
    #[track_caller]
    /// A check before anything is sent: its failure refuses the input, settled,
    /// and marks the error so the update ends there, never blocking the router.
    pub(in super::super) fn input_preflight<T>(
        &mut self,
        update: &Incoming,
        result: Result<T>,
    ) -> Result<T> {
        let Err(error) = result else {
            return result;
        };
        // It says nothing of the input, which waits.
        if self.unlisted(&error) {
            return Err(error.context(unlisted::Untaken));
        }
        // A stop is no failure of the input: its claim stays, and the next run tells the owner.
        self.active()?;
        delivery_event(DeliveryEvent::PreflightFailed, update, Some(&error));
        self.refuse_input(update, Refusal::Preflight)?;
        Err(error.context(PreflightRefused))
    }
}
