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
        Pending::Terminate { .. } => "stop",
        Pending::DeleteTopic { .. } => "topic deletion",
        Pending::Close | Pending::Reopen => "archive change",
        Pending::Notice => "notice",
        Pending::Blocked => "blocked operation",
    }
}

impl Router {
    /// An uncertain interrupt only ever ends a running turn. Once its exact
    /// process is seen out of that turn, it can do nothing more: it settles
    /// at once, never repeated, instead of holding the chat's replies and
    /// turn end until the fence timeout.
    pub(super) fn settle_interrupts(&mut self, agents: &[Agent]) -> Result<()> {
        let mut settled = false;
        for index in 0..self.state.topics.len() {
            let topic = &self.state.topics[index];
            if !matches!(topic.pending, Some(Pending::Interrupt { .. }))
                || !recovery::supported(&self.state, topic)
            {
                continue;
            }
            // Only the exact process seen idle settles it; one gone or
            // replaced keeps the fence until its timeout.
            let ended = agents.iter().any(|agent| {
                agent.process_key == topic.process_key
                    && agent.conversation_key == topic.conversation_key
                    && !matches!(agent.state, AgentState::Running | AgentState::Unknown)
            });
            if ended {
                recovery::retire_fence(&mut self.state, index, recovery::Disposition::TurnEnded)?;
                settled = true;
            }
        }
        if settled {
            self.save()?;
        }
        Ok(())
    }

    /// Retire fences and notice intents that stayed uncertain past the timeout.
    /// First sightings are kept in memory, so a restart only delays expiry.
    pub(super) fn expire_fences(&mut self) -> Result<()> {
        self.active()?;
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
            if matches!(pending, Pending::Reply { .. }) {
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
