//! Expiration of stalled pending reply deliveries.

use super::*;

/// How long a reply that may have been shown holds its chat.
const REPLY_HELD_MS: i64 = 15 * 60 * 1000;

impl Router {
    /// A reply an earlier router was posting when it ended: nothing will confirm
    /// it any more, so it is given up at the first look, never sent again, and the
    /// chat isn't held until the timeout.
    pub(crate) fn settle_earlier_deliveries(&mut self) -> Result<()> {
        if std::mem::replace(&mut self.earlier_settled, true) {
            return Ok(());
        }
        self.active()?;
        let mut changed = false;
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
            self.state.idle_observations.remove(&topic.conversation_key);
            changed = true;
        }
        if changed {
            // No reconciliation or transport call may precede this checkpoint.
            self.save()?;
        }
        Ok(())
    }

    pub(crate) fn expire_pending_deliveries(&mut self, now_ms: i64) -> Result<()> {
        self.active()?;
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
            if now_ms.saturating_sub(started) < REPLY_HELD_MS {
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
