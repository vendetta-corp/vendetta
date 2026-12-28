//! Expiration of stalled pending reply deliveries.

use super::*;

/// How long a reply that may have been shown holds its chat. `VENDETTA_TEST_REPLY_HELD_MS` in a test.
const REPLY_HELD: Duration = Duration::from_secs(15 * 60);

impl Router {
    /// What an earlier process was showing when it ended, where the chats live
    /// in memory (`Capabilities::shows_from_memory`): nothing of it is left to
    /// repeat, and a reply is in the history, which the chat reads again even if
    /// its messages outlived the router. It settles at the first look, so the
    /// chat isn't held until the timeout.
    pub(crate) fn settle_earlier_deliveries(&mut self) -> Result<()> {
        if std::mem::replace(&mut self.earlier_settled, true)
            || !self.transport.capabilities().shows_from_memory
        {
            return Ok(());
        }
        self.active()?;
        let mut changed = false;
        let mut lacking = Vec::new();
        for topic in &mut self.state.topics {
            let Some(Pending::Reply { message_id, .. }) = &topic.pending else {
                continue;
            };
            let progress = topic
                .progress
                .iter_mut()
                .find(|progress| progress.message_id == *message_id)
                .context("An earlier reply lacks its durable chunk checkpoint")?;
            progress.chunks = progress.total_chunks;
            topic.pending = None;
            lacking.extend(topic.destination.clone());
            self.state.idle_observations.remove(&topic.conversation_key);
            changed = true;
        }
        if changed {
            // No reconciliation or transport call may precede this checkpoint.
            self.save()?;
        }
        for destination in &lacking {
            self.transport.unrecorded().history_lacking(destination);
        }
        Ok(())
    }

    pub(crate) fn expire_pending_deliveries(&mut self, now_ms: i64) -> Result<()> {
        self.active()?;
        let held = vendetta_protocol::deadline("REPLY_HELD", REPLY_HELD).as_millis() as i64;
        let mut changed = false;
        for topic in &mut self.state.topics {
            let Some(Pending::Reply {
                message_id,
                started_ms,
                ..
            }) = &mut topic.pending
            else {
                continue;
            };
            let Some(started) = *started_ms else {
                *started_ms = Some(now_ms);
                changed = true;
                continue;
            };
            if now_ms.saturating_sub(started) < held {
                continue;
            }
            let progress = topic
                .progress
                .iter_mut()
                .find(|progress| progress.message_id == *message_id)
                .context("Expired reply lacks its durable chunk checkpoint")?;
            // Consume the entire logical reply, not just the uncertain chunk.
            // The transcript cursor will advance normally; no delivery receipt or
            // final reference is fabricated for the skipped remainder.
            progress.chunks = progress.total_chunks;
            topic.pending = None;
            self.state.idle_observations.remove(&topic.conversation_key);
            changed = true;
        }
        if changed {
            // No reconciliation or transport call may precede this checkpoint.
            self.save()?;
        }
        Ok(())
    }
}
