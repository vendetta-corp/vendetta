//! Target conversation selection and bound-command dispatch for owner input.

use super::super::*;
use super::{Command, Target, done};

impl Router {
    /// The conversation the input goes to, and the commands bound to it.
    pub(in super::super) fn input_target(
        &mut self,
        update: &Incoming,
        initial: Option<&Agent>,
        input: &Command,
    ) -> Result<Option<Target>> {
        let text = input.text.as_ref();
        let command = input.command;
        let slash = input.slash;
        // Unknown commands deliberately continue through the normal guarded input path.
        let root = update.destination.thread.is_none()
            && (self.has_master
                || !self
                    .state
                    .topics
                    .iter()
                    .any(|topic| topic.destination.as_ref() == Some(&update.destination)));
        if update.destination.thread.is_none() && command == Some("/delete") {
            return done(self.notice(&update.destination, "Use /delete inside the exact agent topic you want to remove. The root chat cannot be deleted."));
        }
        if root
            && self.state.topics.iter().any(|topic| {
                matches!(
                    &topic.pending,
                    Some(Pending::ConversationReset { master: true, .. })
                )
            })
        {
            return done(self.rejected_input(update, Refusal::ResetUnconfirmed, "Master reset is still unconfirmed. Nothing was sent or started; the reset will not be repeated."));
        }
        // A Retry is bound to one live process: before any target is chosen,
        // so nothing is resumed or started for it.
        if let Some(expected) = &update.expected_agent {
            let agents = self.discover();
            let agents = self.input_preflight(update, agents)?;
            let live = agents.iter().any(|agent| {
                agent.id == expected.0
                    && agent.process_key == expected.1
                    && agent.conversation_key == expected.2
            });
            let bound = if root {
                self.master(&agents)
                    .is_some_and(|master| master.process_key == expected.1)
            } else {
                self.state.topics.iter().any(|topic| {
                    topic.destination.as_ref() == Some(&update.destination)
                        && topic.process_key == expected.1
                        && topic.conversation_key == expected.2
                        && !topic.deleted
                        && !topic.superseded
                })
            };
            if !live || !bound {
                return done(self.rejected_input(
                    update,
                    Refusal::RetryAgentGone,
                    RETRY_AGENT_GONE,
                ));
            }
        }
        let key = if let Some(expected) = initial {
            ensure!(
                update.authorized
                    && !self.notice_pending(&update.destination)
                    && self
                        .state
                        .topics
                        .iter()
                        .any(
                            |topic| topic.destination.as_ref() == Some(&update.destination)
                                && topic.conversation_key == expected.conversation_key
                                && topic.process_key == expected.process_key
                                && topic.pending.is_none()
                                && !topic.deleted
                                && !topic.superseded
                                && !topic.closing
                        ),
                "Initial prompt binding changed"
            );
            expected.conversation_key.clone()
        } else if root {
            let agents = self.discover();
            let agents = self.input_preflight(update, agents)?;
            if let Some(master) = self.master(&agents) {
                let master = master.clone();
                if self.master_start
                    && !slash
                    && update.callback.is_none()
                    && update.reply_to.is_none()
                    && (!self.has(master.provider.as_str(), Capability::Transcripts)
                        || !master.session_id.is_empty())
                    && !master.question_pending
                    && matches!(
                        master.state,
                        AgentState::Idle | AgentState::Input | AgentState::Running
                    )
                {
                    let confirmation = self.confirm_root_master(&master);
                    self.input_preflight(update, confirmation)?;
                }
                master.conversation_key.clone()
            } else if self.master_start
                && self.has_master
                && !agents.iter().any(|agent| self.is_master(agent))
                && !slash
                && update.authorized
                && update.callback.is_none()
                && update.reply_to.is_none()
                && update.reply_voice.is_none()
                && update.reply_photo.is_none()
                && update.reply_document.is_none()
                && (update.photo.is_some()
                    || update.document.is_some()
                    || update.voice.is_some()
                    || update.marks.is_some()
                    || !text.trim().is_empty())
                && text.len() <= 65536
                && !text
                    .chars()
                    .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
                && (update.voice.is_none() || self.transcriber.is_some())
            {
                // The Master's own restart brings it back: starting one competes.
                let master = self.state.topics.iter().position(|topic| {
                    self.last_master.as_ref() == Some(&topic.conversation_key) && !topic.deleted
                });
                if let Some(index) = master
                    && self.restarting(index)
                {
                    if !self.holds_behind_approval(index, update) {
                        return done(self.rejected_input(
                            update,
                            Refusal::NoMaster,
                            "The Master is restarting. Nothing was sent; send it again shortly.",
                        ));
                    }
                    let topic = &self.state.topics[index];
                    let (key, process) =
                        (topic.conversation_key.clone(), topic.process_key.clone());
                    return done(self.hold_for_exit(update, &key, &process));
                }
                match self.start_root_master() {
                    Ok(master) => master.conversation_key,
                    Err(error) => return done(self.rejected_input(
                        update,
                        Refusal::NoMaster,
                        &format!(
                            "Nothing was submitted and this prompt will not be replayed. {error}"
                        ),
                    )),
                }
            } else if !self.has_master {
                return done(self.rejected_input(
                    update,
                    Refusal::NoMaster,
                    &format!(
                        "There is no Master here. Open an agent's topic to talk to it.\n\n{}",
                        commands::help()
                    ),
                ));
            } else {
                return done(self.rejected_input(update, Refusal::NoMaster, &format!("No unique Master is configured and live. Open an agent topic to select a target.\n\n{}", commands::help())));
            }
        } else if let Some(topic) = self
            .state
            .topics
            .iter()
            .find(|topic| topic.destination.as_ref() == Some(&update.destination))
        {
            topic.conversation_key.clone()
        } else {
            return done(self.rejected_input(update, Refusal::NotBound, "This topic is not bound to a live agent conversation. Use /agents or /help; no text was sent."));
        };
        let Some(index) = self
            .state
            .topics
            .iter()
            .position(|topic| topic.conversation_key == key)
        else {
            return done(self.rejected_input(update, Refusal::NotReady, "The selected agent topic is not ready yet. Nothing was sent; retry after it appears."));
        };
        if self.deletion_asked(index) {
            return done(self.rejected_input(update, Refusal::Deleting, "This conversation has an explicit local deletion request. Routing is blocked; inspect its durable deletion receipt."));
        }
        if recovery::quarantined_create(&self.state.topics[index]) {
            return done(self.rejected_input(update, Refusal::Quarantined, "This conversation's uncertain topic creation was retired without replay. It is quarantined and cannot be routed or deleted here."));
        }
        let provider = self.state.topics[index].provider.clone();
        let queued = input.queue && self.has(&provider, Capability::QueuesPrompts);
        let message = initial.is_none()
            && (update.media_group_id.is_none() || update.album_target.is_some())
            && (command.is_none() || queued)
            && update.callback.is_none()
            && update.authorized
            && (update.voice.is_some()
                || update.photo.is_some()
                || update.document.is_some()
                || update.marks.is_some()
                || !text.trim().is_empty())
            && text.len() <= 65536
            && !text
                .chars()
                .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
            && update.reply_to.is_none();
        let prompt = message && !root;
        let ordinary_prompt = prompt && command.is_none();
        if update.album_target.as_ref().is_some_and(|(key, process)| {
            *key != self.state.topics[index].conversation_key
                || *process != self.state.topics[index].process_key
        }) {
            return done(self.rejected_input(
                update,
                Refusal::AgentChanged,
                "The agent bound when album collection began has changed. Nothing was submitted.",
            ));
        }
        let ordinary = ordinary_prompt && !commands::new_command(text);
        let saved = if ordinary {
            self.saved_for(index, update)
        } else {
            None
        };
        // A marked send's second pass was already in order when it first came.
        let second_pass = update.heard_voice.is_some()
            || update
                .marks
                .as_ref()
                .is_some_and(|pending| pending.heard.is_some());
        if matches!(
            self.state.topics[index].pending,
            Some(Pending::Terminate { sequence, .. }) if sequence != update.sequence
        ) && initial.is_none()
            && saved.is_none()
        {
            // Held, a reset would go as a prompt.
            let restores = self.restores(index, ordinary, queued && !root);
            return done(self.input_while_exiting(update, index, restores));
        }
        if matches!(text.split_whitespace().next(), Some("/new" | "/clear"))
            && let Some(refusal) = self
                .harnesses()
                .get(&provider)
                .and_then(|harness| harness.reset_refusal.clone())
        {
            return done(self.rejected_input(update, Refusal::LocalReset, &refusal));
        }
        // Nothing overtakes what this chat sent before it, nor its /stop.
        if (self.held_prompts.contains_key(&key) || self.held_stops.contains_key(&key))
            && message
            && (!root || self.state.topics[index].destination.as_ref() == Some(&update.destination))
            && !second_pass
        {
            // A reset is no prompt: held, it would go as one.
            if self.transport.capabilities().owner_chat
                && commands::new_command(text)
                && (root || self.has(&provider, Capability::ResetsFromChat))
            {
                return done(self.rejected_input(update, Refusal::LocalReset, "Messages still wait for this agent, so /new was not run. Send it again once they went."));
            }
            // A dialog left open has its card again.
            self.left_dialogs.remove(&key);
            if !self.held_prompts.contains_key(&key) {
                let process = self.state.topics[index].process_key.clone();
                if self.hold_input(update, &key, &process, "16 messages already wait for the agent. This one was not sent or held; send it again once they went.")? {
                    self.show_held(update)?;
                }
                return Ok(None);
            }
            return done(self.hold_followup_prompt(update, &key));
        }
        if command == Some("/status")
            && let Some(summary) = self.idle_topic_status(&self.state.topics[index])
        {
            return done(self.notice(
                &update.destination,
                &format!("{}\n{summary}", self.idle_scope_status()),
            ));
        }
        let sending_pending = self.sending_pending(&update.destination);
        self.release_earlier_input(index, update.sequence)?;
        // The owner's new /stop supersedes an uncertain interrupt, or interrupts
        // past a confirming off-thread send: both leave no prompt replayed.
        if (self.state.topics[index].pending.is_some()
            && saved.is_none()
            && !(ordinary_prompt
                && matches!(
                    self.state.topics[index].pending,
                    Some(Pending::Input { .. } | Pending::Resume { .. })
                ))
            && !(command == Some("/stop")
                && (matches!(
                    self.state.topics[index].pending,
                    Some(Pending::Interrupt { sequence }) if sequence != update.sequence
                ) || (sending_pending
                    && matches!(
                        self.state.topics[index].pending,
                        Some(Pending::Input { .. })
                    ))
                    || self.resume_held(index))))
            || (self.state.topics[index].superseded && command != Some("/delete"))
        {
            return done(self.rejected_input(update, Refusal::Blocked, "This agent topic is blocked by an uncertain operation or superseded identity. Nothing was sent. Inspect its terminal and messaging state before recovery."));
        }
        if initial.is_none()
            && self.transport.capabilities().owner_chat
            && commands::new_command(text)
        {
            let agents = self.discover();
            let agents = self.input_preflight(update, agents)?;
            // The worker's flag selects the Master, never merging worker
            // identities. The durable binding must still match exactly.
            let master = self
                .master(&agents)
                .filter(|agent| agent.conversation_key == key);
            let targets_master = root
                || agents
                    .iter()
                    .any(|agent| agent.conversation_key == key && self.is_master(agent));
            if targets_master || {
                let provider = self.state.topics[index].provider.clone();
                self.has(&provider, Capability::ResetsFromChat)
            } {
                if text.trim() != "/new" {
                    self.refuse_input(update, Refusal::InvalidCommand)?;
                    bail!("Conversation reset requires /new without arguments");
                }
                let agent = if targets_master {
                    master
                        .cloned()
                        .context("Master reset requires one live configured Master")
                } else {
                    self.target(&key, false)
                };
                let agent = self.input_preflight(update, agent)?;
                if waiting::stopping(&agent) {
                    let restores = self.restores(index, false, false);
                    return done(self.input_while_stopping(update, &agent, restores));
                }
                return done(self.reset_conversation(index, update, &agent, text));
            }
        }
        if command == Some("/delete") {
            if self.transport.capabilities().deletes_unconfirmed {
                return done(self.delete_topic(index, update.sequence));
            }
            return done(self.confirm_delete(index, update.sequence));
        }
        if command == Some("/stop") && self.transport.capabilities().owner_chat {
            if self.transport.capabilities().stop_guards_state
                && let Ok(agents) = self.discover()
                && let Some(agent) = agents.iter().find(|agent| agent.conversation_key == key)
                && unique(&agents, agent)
                && agent.process_key == self.state.topics[index].process_key
                && agent.state == AgentState::Unknown
                && !agent.question_pending
                && !waiting::stopping(agent)
            {
                return done(self.hold_stop(update, agent));
            }
            let ended = self.terminate_topic(index, update.sequence, true)?;
            let (stopping, continues) = match ended {
                reset::Terminated::Refused => return Ok(None),
                reset::Terminated::Exited { continues } => (None, continues),
                reset::Terminated::Stopping { continues } => {
                    let then = if root || !self.state.topics[index].session_known {
                        "Messages sent here before it has exited are refused."
                    } else {
                        "The conversation and topic are preserved. Messages sent here meanwhile wait, and restore it once it has exited."
                    };
                    let said = format!(
                        "The agent was told to stop and is still stopping; it is not told again. {then}"
                    );
                    (Some(said), continues)
                }
            };
            let dropped = self.drop_waiting(&key)?;
            // Archived before anything is said: a notice left uncertain holds
            // the topic back. What it could not do now keeps no notice from the
            // chat: every tick archives it again, and says what is in its way.
            let said = stopping.unwrap_or_else(|| {
                let _ = self.archive(index);
                format!("Agent exit confirmed. {}", self.preserved(index))
            });
            if let Some(dropped) = dropped {
                self.notice(&update.destination, &dropped)?;
            }
            let why = continues.map_or(String::new(), |why| format!(" {why}"));
            return done(self.notice(&update.destination, &format!("{said}{why}")));
        }
        Ok(Some(Target {
            root,
            key,
            index,
            ordinary_prompt,
            saved,
        }))
    }

    /// The conversation of topic `index` as its worker takes `update` for it,
    /// saved, while no agent runs it or a stop or restart is ending the one
    /// that does: the worker starts it again for that message, once. None for
    /// what goes another way, which says why where it can't.
    fn saved_for(&mut self, index: usize, update: &Incoming) -> Option<Agent> {
        let topic = &self.state.topics[index];
        let waits = match topic.pending {
            None | Some(Pending::Input { .. }) => true,
            // What came before the stop is dropped with it.
            Some(Pending::Terminate { sequence, delete }) => !delete && sequence < update.sequence,
            _ => false,
        };
        let key = topic.conversation_key.clone();
        if update.request.is_none()
            || !waits
            || !topic.session_known
            || topic.deleted
            || topic.superseded
            || self.held_prompts.contains_key(&key)
            || self.held_stops.contains_key(&key)
        {
            return None;
        }
        let agents = self.discover().ok()?;
        if let Some(agent) = agents.iter().find(|agent| agent.conversation_key == key) {
            let ending = waiting::stopping(agent) && unique(&agents, agent);
            return (ending && Self::can_be_saved(update, agent)).then(|| agent.clone());
        }
        if self.unnamed(index) {
            return None;
        }
        let history = self
            .call("list_history", json!({"conversation_key": key}))
            .ok()?;
        let mut entries = history["entries"]
            .as_array()?
            .iter()
            .filter(|entry| entry["conversation_key"] == key.as_str());
        let entry = entries.next().filter(|_| entries.next().is_none())?;
        // As it is listed once it runs.
        let mut agent = entry.clone();
        agent["state"] = json!("unknown");
        let agent: Agent = serde_json::from_value(agent).ok()?;
        Self::can_be_saved(update, &agent).then_some(agent)
    }
}
