//! Idle-timeout activity observation and stop scheduling.

use super::*;

/// Durable so that worker restarts keep elapsed inactivity. The activity key is
/// rebuilt from the transcript and pane on every check, so activity during
/// downtime still restarts the grace.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Observation {
    pub(super) activity_key: String,
    process_key: String,
    pub(super) since_ms: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum StopPhase {
    Requested,
    Exited,
    NoticeAttempted,
}

/// No handles or prompt text: immutable exact process provenance survives restart.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Stop {
    conversation_key: String,
    process_key: String,
    provider: String,
    destination: Destination,
    phase: StopPhase,
}

impl Stop {
    pub(super) fn conversation_key(&self) -> &str {
        &self.conversation_key
    }
}

pub(super) struct HeldPrompt {
    pub(super) updates: std::collections::VecDeque<Incoming>,
    pub(super) process_key: String,
    /// It waits for that process to exit, and goes to the conversation after.
    pub(super) after_exit: bool,
    /// Since when that process takes nothing, for a reason not known yet.
    pub(super) lost: Option<Instant>,
    /// Its agent has exited, and its last answer is not known to have arrived:
    /// once that settles, the first restores the conversation.
    pub(super) behind_last_answer: bool,
    pub(super) wait: waiting::Wait,
}

impl HeldPrompt {
    pub(super) fn len(&self) -> usize {
        self.updates.len()
    }

    /// The owner's message that goes first, by its ID.
    pub(super) fn first(&self) -> Option<String> {
        self.updates.front()?.message_id.clone()
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HeldReceipt {
    conversation_key: String,
    destination: Destination,
    sequences: Vec<i64>,
    recovery_notified: bool,
}

const MAX_HELD_PROMPTS: usize = 16;

#[derive(Debug)]
pub(super) struct ResumeNotReady(pub(super) String);

impl std::fmt::Display for ResumeNotReady {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The exact resumed process is not ready; no prompt was submitted")
    }
}
impl std::error::Error for ResumeNotReady {}

#[derive(Clone, Deserialize)]
pub(super) struct IdleStatus {
    id: String,
    eligible: bool,
    reason: String,
    activity_key: String,
}

impl State {
    /// The time its agent has been idle, the inactivity stop and held prompts of
    /// the chat at `destination` follow its topic from key `old` to `new`.
    pub(super) fn rekey_idle_records(&mut self, destination: &Destination, old: &str, new: &str) {
        if let Some(mut observed) = self.idle_observations.remove(old) {
            observed.process_key = topics::same_form(&observed.process_key, new);
            self.idle_observations
                .entry(new.to_owned())
                .or_insert(observed);
        }
        for stop in &mut self.idle_stops {
            if stop.conversation_key == old && stop.destination == *destination {
                new.clone_into(&mut stop.conversation_key);
                stop.process_key = topics::same_form(&stop.process_key, new);
            }
        }
        for receipt in &mut self.held_inputs {
            if receipt.conversation_key == old && receipt.destination == *destination {
                new.clone_into(&mut receipt.conversation_key);
            }
        }
    }

    /// The inactivity stop and held prompts of the chat at `destination`, under
    /// `key`, go with that chat.
    pub(super) fn drop_idle_records(&mut self, destination: &Destination, key: &str) {
        self.idle_stops
            .retain(|stop| !(stop.conversation_key == key && stop.destination == *destination));
        self.held_inputs.retain(|receipt| {
            !(receipt.conversation_key == key && receipt.destination == *destination)
        });
    }

    /// Whether a prompt of conversation `key` is held and its loss unreported.
    pub(super) fn holds_input(&self, key: &str) -> bool {
        self.held_inputs
            .iter()
            .any(|receipt| receipt.conversation_key == key && !receipt.recovery_notified)
    }

    /// Inactivity stops and held prompts naming no topic of theirs, as
    /// validation requires; each is logged.
    pub(super) fn drop_orphan_idle_records(&mut self) {
        let platform = self.platform.clone();
        let owned = |topics: &[Topic], key: &str, destination: &Destination| {
            topics.iter().any(|topic| {
                topic.conversation_key == key && topic.destination.as_ref() == Some(destination)
            })
        };
        let topics = std::mem::take(&mut self.topics);
        self.idle_stops.retain(|stop| {
            let kept = owned(&topics, &stop.conversation_key, &stop.destination);
            if !kept {
                let hash = vendetta_protocol::reference::key_hash(&stop.conversation_key);
                eprintln!("{platform} messaging: dropped conversation {hash}'s inactivity stop, which names no topic of its");
            }
            kept
        });
        self.held_inputs.retain(|receipt| {
            let kept = owned(&topics, &receipt.conversation_key, &receipt.destination);
            if !kept {
                let hash = vendetta_protocol::reference::key_hash(&receipt.conversation_key);
                eprintln!("{platform} messaging: dropped conversation {hash}'s held prompts, which name no topic of theirs");
            }
            kept
        });
        self.topics = topics;
    }

    pub(super) fn validate_idle_stops(&self) -> Result<()> {
        ensure!(
            self.idle_stops.len() <= MAX_TOPICS,
            "Too many inactivity stop records"
        );
        ensure!(
            self.held_inputs.len() <= MAX_TOPICS,
            "Too many held input receipts"
        );
        ensure!(
            self.idle_observations.len() <= MAX_TOPICS
                && self.idle_observations.iter().all(|(key, observation)| {
                    bounded(key, 8192)
                        && bounded(&observation.activity_key, 8192)
                        && bounded(&observation.process_key, 8192)
                }),
            "Invalid inactivity observations"
        );
        let mut held_keys = HashSet::new();
        for receipt in &self.held_inputs {
            ensure!(
                held_keys.insert(&receipt.conversation_key)
                    && !receipt.sequences.is_empty()
                    && receipt.sequences.len() <= MAX_HELD_PROMPTS
                    && receipt.sequences.windows(2).all(|pair| pair[0] < pair[1])
                    && receipt.sequences.iter().all(|sequence| *sequence >= 0
                        && self.offset.is_some_and(|offset| *sequence < offset))
                    && self
                        .topics
                        .iter()
                        .any(|topic| topic.conversation_key == receipt.conversation_key
                            && topic.destination.as_ref() == Some(&receipt.destination)),
                "Invalid held input metadata"
            );
        }
        let mut conversations = HashSet::new();
        for stop in &self.idle_stops {
            ensure!(
                bounded(&stop.conversation_key, 8192)
                    && bounded(&stop.process_key, 8192)
                    && bounded(&stop.provider, 64)
                    && conversations.insert(&stop.conversation_key)
                    && crate::owner_chat(&self.platform)
                    && self.topics.iter().any(|topic| {
                        topic.conversation_key == stop.conversation_key
                            && topic.provider == stop.provider
                            && topic.destination.as_ref() == Some(&stop.destination)
                    }),
                "Invalid inactivity stop provenance"
            );
        }
        Ok(())
    }
}

impl Router {
    pub(crate) fn configure_idle_timeout(&mut self, settings: super::super::IdleTimeoutSettings) {
        // Elapsed inactivity is independent of the limit, and every open applies
        // the configured settings over the defaults.
        if self.idle_timeout.enabled != settings.enabled {
            self.state.idle_observations.clear();
        }
        self.idle_timeout = settings;
    }

    pub(super) fn touch_idle_destination(&mut self, destination: &Destination) {
        for topic in &self.state.topics {
            if topic.destination.as_ref() == Some(destination) {
                self.state.idle_observations.remove(&topic.conversation_key);
            }
        }
    }

    pub(super) fn forget_idle_observations(&mut self) -> Result<()> {
        if self.state.idle_observations.is_empty() {
            return Ok(());
        }
        self.state.idle_observations.clear();
        self.save()
    }

    pub(super) fn idle_stop_requested(&self, key: &str, process: &str) -> bool {
        self.state
            .idle_stops
            .iter()
            .any(|stop| stop.conversation_key == key && stop.process_key == process)
    }

    pub(super) fn idle_exit_unconfirmed(&self, key: &str, process: &str) -> bool {
        self.state.idle_stops.iter().any(|stop| {
            stop.conversation_key == key
                && stop.process_key == process
                && stop.phase == StopPhase::Requested
        })
    }

    fn idle_exclusion(&self, agent: &Agent) -> Option<&'static str> {
        if !self.idle_timeout.enabled {
            return Some("disabled");
        }
        if !self.transport.capabilities().owner_chat {
            return Some("excluded: only Telegram- and app-bound conversations are in scope");
        }
        if self.is_master(agent) {
            return Some("excluded: configured Master is protected");
        }
        let Some(topic) = self.state.topics.iter().find(|topic| {
            topic.conversation_key == agent.conversation_key
                && topic.process_key == agent.process_key
                && topic.provider == agent.provider
        }) else {
            return Some("excluded: no exact Telegram conversation binding");
        };
        if !topic.session_known
            || topic.destination.is_none()
            || topic.deleted
            || topic.superseded
            || topic.closed
            || topic.closing
        {
            return Some("excluded: unbound, closed, or unsupported conversation");
        }
        if topic.pending.is_some()
            || topic
                .running
                .as_ref()
                .is_some_and(|running| running.uncertain)
            || topic.question_pending
            || agent.question_pending
            || self.held_prompts.contains_key(&agent.conversation_key)
            || self
                .spoken
                .iter()
                .any(|send| send.key == agent.conversation_key)
            || topic.destination.as_ref().is_some_and(|destination| {
                self.notice_pending(destination)
                    || self
                        .state
                        .albums
                        .iter()
                        .any(|album| album.collecting && album.destination == *destination)
            })
        {
            return Some("excluded: pending input, delivery, question, or mutation");
        }
        if self.state.idle_stops.iter().any(|stop| {
            stop.conversation_key == agent.conversation_key && stop.process_key == agent.process_key
        }) {
            return Some(
                "action needed: timeout already requested for this process; it will not be signaled again",
            );
        }
        None
    }

    pub(super) fn idle_scope_status(&self) -> String {
        if !self.idle_timeout.enabled {
            return "Inactivity auto-stop: disabled.".into();
        }
        format!(
            "Inactivity auto-stop: {} seconds of observed inactivity, managed resumable agents bound to Telegram or the app only. Unbound/unsupported agents and Master/controllers are excluded. Working, approval, question, unknown, or uncertain states cannot expire, but an agent whose native bridge stopped reporting longer ago than that, last idle, can. Worker restarts keep the elapsed time.",
            self.idle_timeout.timeout_secs
        )
    }

    pub(super) fn idle_topic_status(&self, topic: &Topic) -> Option<String> {
        if let Some(receipt) = self
            .state
            .held_inputs
            .iter()
            .find(|receipt| receipt.conversation_key == topic.conversation_key)
        {
            return Some(format!(
                "{} unsent prompt(s): {}.",
                receipt.sequences.len(),
                if self.held_in_memory(&topic.conversation_key) {
                    "held in memory, waiting for exact process readiness; later prompts remain ordered"
                } else {
                    "lost on worker interruption, not submitted; inspect the terminal and resend in order"
                }
            ));
        }
        self.state.idle_stops.iter().find(|stop| stop.conversation_key == topic.conversation_key
            && stop.process_key == topic.process_key).map(|stop| match stop.phase {
                StopPhase::Requested => "Inactivity pause requested; exact exit is unconfirmed. Action needed: inspect the terminal. No repeat signal is authorized.".into(),
                StopPhase::Exited | StopPhase::NoticeAttempted => "Paused due to inactivity; exact process exit confirmed. A normal prompt resumes this saved conversation.".into(),
            })
    }

    pub(super) fn retire_lost_inputs(&mut self, destination: &Destination) {
        let mut held = std::mem::take(&mut self.state.held_inputs);
        held.retain(|receipt| {
            receipt.destination != *destination
                || !receipt.recovery_notified
                || self.held_in_memory(&receipt.conversation_key)
        });
        self.state.held_inputs = held;
    }

    pub(super) fn idle_agent_reason(&mut self, agent: &Agent) -> String {
        if let Some(reason) = self.idle_exclusion(agent) {
            return format!("inactivity auto-stop {reason}");
        }
        match self.idle_status(agent) {
            Ok(status) => format!(
                "inactivity auto-stop {}: {}",
                if status.eligible {
                    "eligible"
                } else {
                    "excluded"
                },
                status.reason
            ),
            Err(_) => "inactivity auto-stop excluded: eligibility inspection unavailable".into(),
        }
    }

    fn idle_status(&mut self, agent: &Agent) -> Result<IdleStatus> {
        if let Some(status) = self.cached_idle(agent, self.idle_timeout.timeout_secs) {
            return Ok(status);
        }
        let read = self.reading(agent, |router| {
            router.call("idle_agent_status", json!({"id":agent.id}))
        })?;
        let status: IdleStatus = serde_json::from_value(read)?;
        ensure!(
            status.id == agent.id
                && bounded(&status.reason, 8192)
                && (!status.eligible || bounded(&status.activity_key, 8192)),
            "Invalid inactivity eligibility inspection"
        );
        self.remember_idle(agent, &status);
        Ok(status)
    }

    pub(super) fn check_idle_timeouts(&mut self) -> Result<()> {
        self.idle_timeout.validate()?;
        // Recovery observes only; even disabling the feature must not erase prior intent.
        self.confirm_idle_exits()?;
        if !self.idle_timeout.enabled || !self.transport.capabilities().owner_chat {
            return self.forget_idle_observations();
        }
        let agents = match self.discover_observed() {
            Ok(agents) => agents,
            Err(error) => {
                self.forget_idle_observations()?;
                return Err(error);
            }
        };
        let before = self.state.idle_observations.clone();
        self.state
            .idle_observations
            .retain(|key, _| agents.iter().any(|agent| &agent.conversation_key == key));
        let timeout_ms = self.idle_timeout.timeout_secs as i64 * 1000;
        for agent in &agents {
            // An agent whose native bridge stopped reporting reads unknown;
            // the worker judges it by the state the bridge last knew.
            let stale = agent.state == AgentState::Unknown && agent.bridge_stale_ms.is_some();
            // The worker refuses these too; asking would only rescan for each
            // of them on every change while any agent runs.
            if !unique(&agents, agent)
                || self.idle_exclusion(agent).is_some()
                || !(stale || matches!(agent.state, AgentState::Idle | AgentState::Input))
                || agent.question_pending
                || !agent.managed
            {
                self.state.idle_observations.remove(&agent.conversation_key);
                continue;
            }
            let status = match self.idle_status(agent) {
                Ok(status) if status.eligible => status,
                _ => {
                    self.state.idle_observations.remove(&agent.conversation_key);
                    continue;
                }
            };
            let now = chrono::Utc::now().timestamp_millis();
            let observation = self
                .state
                .idle_observations
                .entry(agent.conversation_key.clone())
                .or_insert_with(|| Observation {
                    activity_key: status.activity_key.clone(),
                    process_key: agent.process_key.clone(),
                    since_ms: now,
                });
            // A clock that moved backwards cannot vouch for elapsed inactivity.
            if observation.activity_key != status.activity_key
                || observation.process_key != agent.process_key
                || observation.since_ms > now
            {
                observation.activity_key.clone_from(&status.activity_key);
                observation.process_key.clone_from(&agent.process_key);
                observation.since_ms = now;
            }
            if now.saturating_sub(observation.since_ms) < timeout_ms
                || (stale
                    && agent
                        .bridge_stale_ms
                        .is_none_or(|at| now.saturating_sub(at) < timeout_ms))
            {
                continue;
            }
            let destination = self
                .state
                .topics
                .iter()
                .find(|topic| topic.conversation_key == agent.conversation_key)
                .and_then(|topic| topic.destination.clone())
                .context("Inactivity binding disappeared")?;
            self.state
                .idle_stops
                .retain(|stop| stop.conversation_key != agent.conversation_key);
            self.state.idle_stops.push(Stop {
                conversation_key: agent.conversation_key.clone(),
                process_key: agent.process_key.clone(),
                provider: agent.provider.to_string(),
                destination,
                phase: StopPhase::Requested,
            });
            self.state.idle_observations.remove(&agent.conversation_key);
            self.save()?;
            // A lost or malformed receipt leaves Requested durable. Never re-signal it.
            let receipt = self.call(
                "close_idle_agent",
                json!({"id":agent.id,"activity_key":status.activity_key}),
            )?;
            ensure!(receipt["id"] == agent.id, "Invalid inactivity stop receipt");
            if receipt["terminated"] == false && receipt["rejected"] == true {
                self.state
                    .idle_stops
                    .retain(|stop| stop.conversation_key != agent.conversation_key);
                self.save()?;
            } else if receipt["terminated"] == true && receipt["rejected"] != true {
                let stop = self
                    .state
                    .idle_stops
                    .last_mut()
                    .context("Inactivity intent disappeared")?;
                stop.phase = StopPhase::Exited;
                self.save()?;
            } else {
                bail!(
                    "Inactivity stop outcome unresolved; exact process will not be signaled again"
                );
            }
        }
        if self.state.idle_observations != before {
            self.save()?;
        }
        self.confirm_idle_exits()
    }

    pub(super) fn confirm_idle_exits(&mut self) -> Result<()> {
        if self
            .state
            .idle_stops
            .iter()
            .any(|stop| stop.phase == StopPhase::Requested)
        {
            let history = self.call("list_history", json!({}))?;
            let entries = history["entries"]
                .as_array()
                .context("Inactivity exit history unavailable")?;
            let mut changed = false;
            for stop in &mut self.state.idle_stops {
                if stop.phase != StopPhase::Requested {
                    continue;
                }
                let mut matching = entries.iter().filter(|entry| {
                    entry["conversation_key"] == stop.conversation_key
                        && entry["process_key"] == stop.process_key
                        && entry["provider"] == stop.provider
                });
                if let Some(entry) = matching.next()
                    && entry["exited"] == true
                    && matching.next().is_none()
                {
                    stop.phase = StopPhase::Exited;
                    changed = true;
                }
            }
            if changed {
                self.save()?;
            }
        }
        Ok(())
    }

    /// Whether a conversation's held input is still in this process's memory:
    /// behind a resume, or behind a marked send being transcribed.
    pub(super) fn held_in_memory(&self, key: &str) -> bool {
        self.held_prompts.contains_key(key)
            || self.held_stops.contains_key(key)
            || self.spoken.iter().any(|send| send.key == key)
            || self.sending.iter().any(|send| send.key == key)
    }

    /// Records input held in memory, so a restart reports it as unsent.
    pub(super) fn record_held_input(
        &mut self,
        key: &str,
        destination: &Destination,
        sequence: i64,
    ) -> Result<()> {
        match self
            .state
            .held_inputs
            .iter_mut()
            .find(|receipt| receipt.conversation_key == key)
        {
            Some(receipt) => receipt.sequences.push(sequence),
            None => self.state.held_inputs.push(HeldReceipt {
                conversation_key: key.into(),
                destination: destination.clone(),
                sequences: vec![sequence],
                recovery_notified: false,
            }),
        }
        self.save()
    }

    /// Forgets held input as it goes; saved with what it does next.
    pub(super) fn release_held_input(&mut self, key: &str, sequence: i64) {
        for receipt in &mut self.state.held_inputs {
            if receipt.conversation_key == key {
                receipt.sequences.retain(|held| *held != sequence);
            }
        }
        self.state
            .held_inputs
            .retain(|receipt| !receipt.sequences.is_empty());
    }

    pub(super) fn hold_resume_prompt(
        &mut self,
        update: &Incoming,
        key: &str,
        process_key: String,
    ) -> Result<()> {
        self.state
            .held_inputs
            .retain(|receipt| receipt.conversation_key != key);
        self.state.held_inputs.push(HeldReceipt {
            conversation_key: key.into(),
            destination: update.destination.clone(),
            sequences: vec![update.sequence],
            recovery_notified: false,
        });
        self.save()?;
        let mut retained = update.clone();
        if let Some((_, process)) = &mut retained.album_target {
            // prompt_target has verified the exact resume launch receipt.
            process.clone_from(&process_key);
        }
        self.held_prompts.insert(
            key.into(),
            HeldPrompt {
                updates: [retained].into(),
                process_key,
                after_exit: false,
                lost: None,
                behind_last_answer: false,
                wait: Default::default(),
            },
        );
        self.notice(&update.destination, "The exact conversation was resumed, but its terminal is not ready. Your original prompt has not been submitted and is held only in this worker's memory. Resolve local approval or questions in the provider terminal; held prompts will then be submitted once in order. Do not resend while held. If the messaging worker restarts, unsent prompt text cannot be recovered and must be sent again after checking readiness.")
    }

    /// Holds input the agent cannot take yet, in sequence order, so a restart
    /// reports it unsent. False when too much waits already: it was refused,
    /// as `full` says.
    pub(super) fn hold_input(
        &mut self,
        update: &Incoming,
        key: &str,
        process_key: &str,
        full: &str,
    ) -> Result<bool> {
        let held = self
            .held_prompts
            .get(key)
            .map_or(0, |held| held.updates.len());
        if held >= MAX_HELD_PROMPTS {
            self.rejected_input(update, Refusal::HeldFull, full)?;
            return Ok(false);
        }
        match self
            .state
            .held_inputs
            .iter_mut()
            .find(|receipt| receipt.conversation_key == key)
        {
            Some(receipt) => {
                let place = receipt
                    .sequences
                    .partition_point(|held| *held < update.sequence);
                receipt.sequences.insert(place, update.sequence);
            }
            None => self.state.held_inputs.push(HeldReceipt {
                conversation_key: key.into(),
                destination: update.destination.clone(),
                sequences: vec![update.sequence],
                recovery_notified: false,
            }),
        }
        self.save()?;
        // Tried and held again, it waits on as before.
        let wait = self.waited.take_if(|(waited, _)| waited == key);
        let wait = wait.map(|(_, wait)| wait).unwrap_or_default();
        let updates = &mut self
            .held_prompts
            .entry(key.into())
            .or_insert_with(|| HeldPrompt {
                updates: Default::default(),
                process_key: process_key.into(),
                after_exit: false,
                lost: None,
                behind_last_answer: false,
                wait,
            })
            .updates;
        let place = updates.partition_point(|held| held.sequence < update.sequence);
        updates.insert(place, update.clone());
        Ok(true)
    }

    pub(super) fn hold_followup_prompt(&mut self, update: &Incoming, key: &str) -> Result<()> {
        let held = self
            .held_prompts
            .get(key)
            .context("Held prompt queue disappeared")?;
        if held.updates.len() >= MAX_HELD_PROMPTS {
            return self.rejected_input(update, Refusal::HeldFull, "The in-memory readiness queue is full (16 prompts). This new prompt was not submitted or queued; wait for the earlier prompts before retrying it.");
        }
        ensure!(
            held.updates
                .back()
                .is_none_or(|last| last.sequence < update.sequence),
            "Held prompt sequence must increase"
        );
        let mut retained = update.clone();
        if let Some((_, process)) = &mut retained.album_target {
            process.clone_from(&held.process_key);
        }
        let receipt = self
            .state
            .held_inputs
            .iter_mut()
            .find(|receipt| receipt.conversation_key == key)
            .context("Held input receipt disappeared")?;
        receipt.sequences.push(update.sequence);
        self.save()?;
        self.held_prompts
            .get_mut(key)
            .unwrap()
            .updates
            .push_back(retained);
        // Where the owner's message shows it, it waits behind the others.
        self.show_held(update)?;
        self.show_why(key, update);
        Ok(())
    }

    /// Takes the owner's message out of the queue held for its agent, or from
    /// behind a send still on its way, when it waits there; true when it did.
    /// A resumed agent's first prompt, whose submission may be under way, stays.
    pub(super) fn cancel_held(&mut self, destination: &Destination, message: &str) -> Result<bool> {
        let Some((key, place)) = self.held_prompts.iter().find_map(|(key, held)| {
            held.updates
                .iter()
                .position(|update| {
                    update.destination == *destination
                        && update.message_id.as_deref() == Some(message)
                })
                .map(|place| (key.clone(), place))
        }) else {
            return self.cancel_behind(destination, message);
        };
        let sequence = self.held_prompts[&key].updates[place].sequence;
        let submitting = self.state.topics.iter().any(|topic| {
            topic.conversation_key == key
                && matches!(topic.pending, Some(Pending::Resume { sequence: pending, .. }) if pending == sequence)
        });
        if submitting {
            return Ok(false);
        }
        let held = self.held_prompts.get_mut(&key).unwrap();
        held.updates.remove(place);
        if place == 0 {
            held.wait.next_try = None;
        }
        let empty = held.updates.is_empty();
        if empty {
            self.held_prompts.remove(&key);
        }
        self.release_held_input(&key, sequence);
        self.save()?;
        Ok(true)
    }

    /// [`Self::cancel_held`] for a message being transcribed, whose
    /// transcription stops, or one behind its chat's send, which is on its way
    /// off this thread or being transcribed.
    fn cancel_behind(&mut self, destination: &Destination, message: &str) -> Result<bool> {
        let heard = self.spoken.iter_mut().find(|send| {
            send.job.is_some()
                && send.update.destination == *destination
                && send.update.message_id.as_deref() == Some(message)
        });
        if let Some(send) = heard {
            // It stays, settled, for the input that waits behind it.
            send.job = None;
            let sequence = send.update.sequence;
            self.state.spoken.retain(|receipt| {
                receipt.destination != *destination || receipt.sequence != sequence
            });
            self.save()?;
            return Ok(true);
        }
        let sending = self
            .sending
            .iter_mut()
            .map(|send| (&send.key, &mut send.held));
        let spoken = self
            .spoken
            .iter_mut()
            .map(|send| (&send.key, &mut send.held));
        let cancelled = sending.chain(spoken).find_map(|(key, held)| {
            let place = held.iter().position(|update| {
                update.destination == *destination && update.message_id.as_deref() == Some(message)
            })?;
            Some((key.clone(), held.remove(place)?.sequence))
        });
        let Some((key, sequence)) = cancelled else {
            return Ok(false);
        };
        self.release_held_input(&key, sequence);
        self.save()?;
        Ok(true)
    }

    /// Drops what waits for the agent and came before the update `sequence`,
    /// never sent: what the chat says of it, when anything did.
    pub(super) fn drop_held_before(&mut self, key: &str, sequence: i64) -> Result<Option<String>> {
        let Some(held) = self.held_prompts.get_mut(key) else {
            return Ok(None);
        };
        let first = held
            .updates
            .partition_point(|update| update.sequence < sequence);
        let dropped: Vec<_> = held.updates.drain(..first).collect();
        if held.updates.is_empty() {
            self.held_prompts.remove(key);
        }
        self.dropped(key, &dropped)
    }

    /// All that waits in memory for conversation `old`, which goes by `key` now:
    /// held messages, those behind a voice note, a send or an album, and the
    /// dialog they wait on.
    pub(super) fn rekey_waiting(&mut self, old: &str, key: &str) {
        let rebind = |target: &mut Option<(String, String)>| {
            if let Some((conversation, process)) = target
                && conversation == old
            {
                key.clone_into(conversation);
                *process = topics::same_form(process, key);
            }
        };
        if let Some(mut held) = self.held_prompts.remove(old) {
            held.process_key = topics::same_form(&held.process_key, key);
            for update in &mut held.updates {
                rebind(&mut update.album_target);
            }
            self.held_prompts.insert(key.to_owned(), held);
        }
        for send in self.spoken.iter_mut().filter(|send| send.key == old) {
            key.clone_into(&mut send.key);
            send.agent.1 = topics::same_form(&send.agent.1, key);
            key.clone_into(&mut send.agent.2);
            rebind(&mut send.update.album_target);
            for update in &mut send.held {
                rebind(&mut update.album_target);
            }
        }
        for send in self.sending.iter_mut().filter(|send| send.key == old) {
            key.clone_into(&mut send.key);
            send.agent.process_key = topics::same_form(&send.agent.process_key, key);
            key.clone_into(&mut send.agent.conversation_key);
            rebind(&mut send.update.album_target);
            for update in &mut send.held {
                rebind(&mut update.album_target);
            }
        }
        self.album_targets().for_each(rebind);
        if let Some(mut stop) = self.held_stops.remove(old) {
            stop.process_key = topics::same_form(&stop.process_key, key);
            self.held_stops.insert(key.to_owned(), stop);
        }
        if let Some(dialog) = self.dialogs.remove(old) {
            self.dialogs.insert(key.to_owned(), dialog);
        }
        if let Some(dialog) = self.left_dialogs.remove(old) {
            self.left_dialogs.insert(key.to_owned(), dialog);
        }
        if let Some(since) = self.unread_held.remove(old) {
            self.unread_held.insert(key.to_owned(), since);
        }
        if let Some(why) = self.uncarded.remove(old) {
            self.uncarded.insert(key.to_owned(), why);
        }
        if let Some(retried) = self.retried.remove(old) {
            self.retried.insert(key.to_owned(), retried);
        }
        if let Some(restored) = self.restored.remove(old) {
            self.restored.insert(key.to_owned(), restored);
        }
        if self.screen_held.remove(old) {
            self.screen_held.insert(key.to_owned());
        }
        if self.last_master.as_deref() == Some(old) {
            self.last_master = Some(key.to_owned());
        }
    }

    pub(super) fn recover_held_inputs(&mut self) -> Result<()> {
        for index in 0..self.state.held_inputs.len() {
            let receipt = &self.state.held_inputs[index];
            if receipt.recovery_notified
                || self.held_in_memory(&receipt.conversation_key)
                || self.notice_pending(&receipt.destination)
            {
                continue;
            }
            let destination = receipt.destination.clone();
            let count = receipt.sequences.len();
            self.recovered.push(destination.clone());
            self.state.held_inputs[index].recovery_notified = true;
            self.save()?;
            self.notice(&destination, &format!("Action needed: {count} unsent prompt(s) were held only in memory, behind a conversation resuming, a question, an approval, an agent stopping, or a voice message being transcribed, when Vendetta restarted. They were not submitted and cannot be recovered after worker interruption. Inspect the provider terminal, then resend those unsent prompts in order. No launch or prompt will be replayed automatically."))?;
        }
        Ok(())
    }

    pub(super) fn retry_held_prompts(&mut self) -> Result<()> {
        if self.held_prompts.is_empty() {
            return Ok(());
        }
        let agents = self.discover()?;
        let keys: Vec<_> = self.held_prompts.keys().cloned().collect();
        for key in keys {
            self.refused = None;
            // What came after a /stop that waits goes after it.
            if self.held_stops.contains_key(&key) {
                continue;
            }
            let held = &self.held_prompts[&key];
            let update = held.updates.front().context("Empty held prompt queue")?;
            // `settle_exits` sends or drops these once their agent has exited.
            if self.state.topics.iter().any(|topic| {
                topic.conversation_key == key
                    && matches!(topic.pending, Some(Pending::Terminate { .. }))
            }) {
                continue;
            }
            // Without its topic, `settle_lost` says what becomes of them.
            if held.behind_last_answer
                && let Some(index) = self.state.topics.iter().position(|topic| {
                    topic.conversation_key == key && !topic.deleted && !topic.superseded
                })
            {
                if self.state.topics[index].pending.is_none() {
                    self.send_held(index)?;
                }
                continue;
            }
            // Held prompts wait behind a marked send being transcribed or a send
            // currently confirming off-thread.
            let destination = update.destination.clone();
            if self.spoken_pending(&destination) || self.sending_ahead(&destination)?.is_some() {
                continue;
            }
            let held = &self.held_prompts[&key];
            let update = held.updates.front().context("Empty held prompt queue")?;
            let bound = self.state.topics.iter().position(|topic| {
                topic.conversation_key == key
                    && !topic.deleted
                    && !topic.superseded
                    && topic.destination.as_ref() == Some(&update.destination)
            });
            let listed = agents.iter().find(|agent| agent.conversation_key == key);
            let alone = listed.is_some_and(|agent| unique(&agents, agent));
            let same = listed.is_some_and(|agent| agent.process_key == held.process_key);
            let (Some(index), true) = (
                bound,
                (same && alone) || { self.settle_lost(&key, listed, alone)? },
            ) else {
                continue;
            };
            let agent = listed.unwrap();
            // It is ending: `settle_lost` sees what becomes of what waits.
            if waiting::stopping(agent) {
                continue;
            }
            let held = self.held_prompts.get_mut(&key).unwrap();
            held.lost = None;
            let update = held.updates.front().context("Empty held prompt queue")?;
            let resuming = match self.state.topics[index].pending {
                None => false,
                Some(Pending::Resume { sequence, .. }) if sequence == update.sequence => true,
                _ => continue, // An uncertain submission blocks all following input.
            };
            let command = super::asking::is_command(update);
            // What is typed, or was refused by the terminal, waits for the
            // card's own reading to show it free; its worker is not asked
            // meanwhile.
            let refused = self.uncarded.contains_key(&key);
            if !resuming && self.terminal_holds(&key) && (refused || self.typed(agent, command)) {
                continue;
            }
            if agent.question_pending
                || !matches!(
                    agent.state,
                    AgentState::Idle | AgentState::Input | AgentState::Running
                )
            {
                self.blocked_again(&key);
                self.say_why(&key, agent, None)?;
                continue;
            }
            // Not known to be ready: it waits, and the other chats' go on.
            if let Some(blocked) = self.reading(agent, |router| router.input_block(agent)) {
                self.active()?;
                self.blocked_again(&key);
                self.say_why(&key, agent, Some(blocked))?;
                continue;
            }
            // Refused though it read as ready: tried again, less and less often.
            let next_try = self.held_prompts[&key].wait.next_try;
            if next_try.is_some_and(|next| Instant::now() < next) {
                self.say_why(&key, agent, Some(waiting::Block::Reason(None)))?;
                continue;
            }
            if self.held_prompts[&key].after_exit && agent.stopping_ms.is_some() {
                self.notice(&destination, "The agent was told to stop 15 minutes ago and still runs. What waited here goes to it now.")?;
            }
            let mut held = self.held_prompts.remove(&key).unwrap();
            held.after_exit = false;
            let mut update = held.updates.pop_front().unwrap();
            // The agent it waited for is this one, whatever process it was then.
            if let Some(target) = &mut update.album_target {
                *target = (key.clone(), agent.process_key.clone());
            }
            if let Some(receipt) = self
                .state
                .held_inputs
                .iter_mut()
                .find(|receipt| receipt.conversation_key == key)
            {
                receipt.sequences.remove(0);
            }
            self.state
                .held_inputs
                .retain(|receipt| !receipt.sequences.is_empty());
            self.state.update = Some(UpdateClaim {
                sequence: update.sequence,
                destination: update.destination.clone(),
            });
            self.state.topics[index].pending = None;
            self.bind_process(index, agent);
            self.state.topics[index].closed = false;
            self.state.topics[index].closing = false;
            self.save()?;
            // Reuse every normal input guard and final pre-send readiness check.
            self.retry(&key, &update);
            let wait = std::mem::take(&mut held.wait);
            held.wait.stop_drops = wait.stop_drops;
            self.waited = Some((key.clone(), wait));
            let mut result = self.handle_input(&update, Some(agent));
            self.waited = None;
            match &result {
                Ok(()) => delivery_event(DeliveryEvent::Handled, &update, None),
                Err(error) => {
                    delivery_event(DeliveryEvent::HandlerFailed, &update, Some(error));
                }
            }
            // Sent but unconfirmed: marked on its message, never resent, and
            // the held prompts after it still go.
            if let Err(error) = &result {
                self.active()?;
                if self.release_unconfirmed(&update, error)? {
                    result = Ok(());
                }
            }
            self.settle_held(&key, &update);
            if !held.updates.is_empty() {
                // Held again behind a new question: the rest wait after it.
                match self.held_prompts.get_mut(&key) {
                    Some(again) => again.updates.extend(held.updates),
                    None => {
                        self.held_prompts.insert(key, held);
                    }
                }
            }
            self.state.update = None;
            self.save()?;
            if result.is_err() {
                self.notice(&update.destination, "The held prompt could not be completed and will not be replayed. Inspect the terminal before retrying: any attempted submission may be uncertain.")?;
            }
        }
        Ok(())
    }
}
