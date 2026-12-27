//! Retirement of expired uncertain operation fences.

use super::*;

/// How long an uncertain operation or notice may block its conversation before
/// it is retired. Nothing is replayed; the owner is told instead.
pub(super) const FENCE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

pub fn label(pending: &Pending) -> &'static str {
    match pending {
        Pending::Create => "topic creation",
        Pending::Reply { .. } => "reply delivery",
        Pending::Input { .. } => "prompt delivery",
        Pending::Resume { .. } => "conversation resume",
        Pending::ConversationReset { .. } => "conversation reset",
        Pending::Interrupt { .. } => "interrupt",
        Pending::Terminate { delete: true, .. } => "chat deletion",
        Pending::Terminate { .. } => "stop",
        Pending::DeleteTopic { .. } => "topic deletion",
        Pending::Close | Pending::Reopen => "archive change",
        Pending::Notice => "notice",
        Pending::Blocked => "blocked operation",
    }
}

impl Router {
    /// An uncertain interrupt only ever ends a running turn. Once its exact
    /// process is seen out of that turn, or exited (the owner's Stop from an
    /// app ends it), it can do nothing more: it settles at once, never
    /// repeated, instead of holding the chat's replies, turn end, and prompts
    /// until the fence timeout.
    pub(super) fn settle_interrupts(&mut self, agents: &[Agent]) -> Result<()> {
        let mut ended = Vec::new();
        let mut unlisted = Vec::new();
        for (index, topic) in self.state.topics.iter().enumerate() {
            if !matches!(topic.pending, Some(Pending::Interrupt { .. }))
                || !recovery::supported(&self.state, topic)
            {
                continue;
            }
            let listed = agents
                .iter()
                .find(|agent| agent.process_key == topic.process_key);
            match listed {
                Some(agent)
                    if agent.conversation_key == topic.conversation_key
                        && !matches!(agent.state, AgentState::Running | AgentState::Unknown) =>
                {
                    ended.push(index)
                }
                Some(_) => {}
                None => unlisted.push(index),
            }
        }
        // A process no longer listed settles only once history says that exact
        // one exited; one gone from view otherwise keeps the fence until its timeout.
        if !unlisted.is_empty()
            && let Ok(history) = self.call("list_history", json!({}))
            && let Some(entries) = history["entries"].as_array()
        {
            for index in unlisted {
                let topic = &self.state.topics[index];
                let mut matching = entries.iter().filter(|entry| {
                    entry["conversation_key"] == topic.conversation_key.as_str()
                        && entry["process_key"] == topic.process_key.as_str()
                        && entry["provider"] == topic.provider.as_str()
                });
                if let Some(entry) = matching.next()
                    && entry["exited"] == true
                    && matching.next().is_none()
                {
                    ended.push(index);
                }
            }
        }
        for &index in &ended {
            recovery::retire_fence(&mut self.state, index, recovery::Disposition::TurnEnded)?;
        }
        if !ended.is_empty() {
            self.save()?;
        }
        Ok(())
    }

    /// An unconfirmed prompt delivery never holds its chat: one an update left
    /// behind (a restart while it was sent) settles at the first look, on every
    /// platform, told once and never resent.
    fn release_inputs(&mut self) -> Result<()> {
        let mut told = Vec::new();
        for index in 0..self.state.topics.len() {
            let topic = &self.state.topics[index];
            let claimed = self
                .state
                .update
                .as_ref()
                .is_some_and(|claim| topic.destination.as_ref() == Some(&claim.destination));
            let in_flight = topic
                .destination
                .as_ref()
                .is_some_and(|destination| self.sending_pending(destination));
            if claimed || in_flight || !matches!(topic.pending, Some(Pending::Input { .. })) {
                continue;
            }
            if let Some(destination) = topic.destination.clone() {
                told.push(destination);
            }
            recovery::release_input(&mut self.state, index)?;
        }
        if told.is_empty() {
            return Ok(());
        }
        // No transport call may precede the release checkpoint.
        self.save()?;
        for destination in told {
            if !self.notice_pending(&destination) {
                let _ = self.notice(&destination, "Vendetta couldn't confirm an earlier message here reached the agent, so it may not have arrived. It won't be sent again on its own.");
            }
        }
        Ok(())
    }

    /// Retire fences and notice intents that stayed uncertain past the timeout.
    /// First sightings are kept in memory, so a restart only delays expiry.
    pub(super) fn expire_fences(&mut self) -> Result<()> {
        self.active()?;
        self.release_inputs()?;
        if !self.transport.capabilities().owner_chat {
            return Ok(());
        }
        let now = Instant::now();
        let mut seen = HashMap::new();
        let mut expired_topics = Vec::new();
        for (index, topic) in self.state.topics.iter().enumerate() {
            let Some(pending) = &topic.pending else {
                continue;
            };
            // A message still being sent is not given up: it ends with its send.
            let sent = matches!(pending, Pending::Input { .. })
                && topic
                    .destination
                    .as_ref()
                    .is_some_and(|destination| self.sending_pending(destination));
            if sent || matches!(pending, Pending::Reply { .. }) {
                continue;
            }
            let key = serde_json::to_string(&(
                "topic",
                &topic.conversation_key,
                &topic.process_key,
                &topic.destination,
                pending,
            ))?;
            let first = self.fence_seen.get(&key).copied().unwrap_or(now);
            if now.duration_since(first) >= FENCE_TIMEOUT && recovery::supported(&self.state, topic)
            {
                expired_topics.push(index);
            }
            seen.insert(key, first);
        }
        let mut expired_notices = Vec::new();
        for (index, notice) in self.state.notices.iter().enumerate() {
            let key = serde_json::to_string(&("notice", index, &notice.destination, notice.chunk))?;
            let first = self.fence_seen.get(&key).copied().unwrap_or(now);
            if now.duration_since(first) >= FENCE_TIMEOUT {
                expired_notices.push(index);
            }
            seen.insert(key, first);
        }
        self.fence_seen = seen;
        if expired_topics.is_empty() && expired_notices.is_empty() {
            return Ok(());
        }
        let mut explain = Vec::new();
        for index in expired_topics {
            let topic = &self.state.topics[index];
            let pending = topic
                .pending
                .as_ref()
                .context("Recovery fence is missing")?;
            let deleting = matches!(pending, Pending::DeleteTopic { .. });
            let label = label(pending);
            let key = topic.conversation_key.clone();
            let destination = topic.destination.clone();
            recovery::retire_fence(&mut self.state, index, recovery::Disposition::Expired)?;
            self.state.idle_observations.remove(&key);
            if deleting {
                self.questions.remove(&key);
                self.handles.remove(&key);
                self.live_text.remove(&key);
            } else if let Some(destination) = destination {
                explain.push((destination, label));
            }
        }
        // Dropping an intent never resends it; later notices may go out again.
        let mut index = 0;
        self.state.notices.retain(|_| {
            let keep = !expired_notices.contains(&index);
            index += 1;
            keep
        });
        // No transport call may precede the retirement checkpoint.
        self.save()?;
        for (destination, label) in explain {
            if !self.notice_pending(&destination) {
                let _ = self.notice(&destination, &format!("An earlier {label} here could not be confirmed and was cleared after 15 minutes without being repeated. Check the agent terminal before retrying."));
            }
        }
        Ok(())
    }
}
