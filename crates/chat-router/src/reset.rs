//! Resetting a conversation, and deleting and stopping agents and their topics: /new, /delete, /stop, and the owner's confirmed deletions.

use super::{running::Drained, *};
use vendetta_protocol::rpc::agents::EndedBy;

impl Router {
    pub(super) fn reset_conversation(
        &mut self,
        index: usize,
        update: &Incoming,
        agent: &Agent,
        text: &str,
    ) -> Result<()> {
        let resets = self.has(agent.provider.as_str(), Capability::ResetsFromChat);
        // After it the topic reads the new conversation: the old one's last
        // answer comes first, and one still held back asks for another /new.
        let topic = &self.state.topics[index];
        if resets
            && text.trim() == "/new"
            && update.authorized
            && topic.pending.is_none()
            && !topic.closed
            && topic.conversation_key == agent.conversation_key
            && topic.process_key == agent.process_key
            && matches!(
                self.drain_replies(index, agent),
                Ok(Drained::Held | Drained::Partly)
            )
        {
            self.refuse_input(update, Refusal::Preflight)?;
            return self.notice(
                &update.destination,
                "The last answer is still on its way, so nothing was reset. Send /new again once it is here.",
            );
        }
        let preflight = (|| -> Result<File> {
            let topic = &self.state.topics[index];
            ensure!(
                update.authorized
                    && text.trim() == "/new"
                    && update.callback.is_none()
                    && update.reply_to.is_none()
                    && update.photo.is_none()
                    && update.voice.is_none()
                    && update.reply_photo.is_none()
                    && update.reply_voice.is_none()
                    && update.document.is_none()
                    && update.reply_document.is_none()
                    && update.reply_text.is_none()
                    && topic.pending.is_none()
                    && topic.session_known
                    && !topic.closed
                    && !topic.closing
                    && !topic.deleted
                    && !topic.superseded
                    && topic.destination.is_some()
                    && topic.provider == agent.provider.as_str()
                    && resets
                    && topic.process_key == agent.process_key
                    && topic.conversation_key == agent.conversation_key
                    && !agent.session_id.is_empty()
                    && matches!(agent.state, AgentState::Idle | AgentState::Input)
                    && !agent.question_pending
                    && bounded(&agent.project, 8192)
                    && bounded(&agent.tmux_session_id, 256)
                    && bounded(&agent.window, 256)
                    && bounded(&agent.pane, 256)
                    && vendetta_protocol::key_provider(&agent.process_key)
                        .is_some_and(|provider| provider == agent.provider.as_str())
                    // A reset reopens the agent's own host pane; a sandbox
                    // agent has none.
                    && agent.sandbox.is_none()
                    && !agent.pane.is_empty()
                    && self
                        .state
                        .offset
                        .is_some_and(|offset| offset > update.sequence),
                "Reset requires an idle known conversation in its exact bound process"
            );
            ensure!(
                self.question_state(agent)?.question.is_none(),
                "Resolve the native question locally before /new"
            );
            let fresh = self.target(&agent.conversation_key, self.is_master(agent))?;
            ensure!(
                fresh.id == agent.id
                    && fresh.process_key == agent.process_key
                    && fresh.tmux_session_id == agent.tmux_session_id
                    && fresh.window == agent.window
                    && fresh.pane == agent.pane
                    && fresh.session_id == agent.session_id
                    && !fresh.question_pending
                    && matches!(fresh.state, AgentState::Idle | AgentState::Input),
                "Agent changed before reset; nothing was sent"
            );
            let directory = self
                .store
                .path
                .parent()
                .context("Missing messaging directory")?;
            let lock = File::open(directory)?;
            lock.lock()?;
            ensure!(
                !self.deletions()?.iter().any(|request| {
                    request.conversation_key == agent.conversation_key
                        || request.process_key == agent.process_key
                }),
                "Agent has a local deletion request; reset was not sent"
            );
            Ok(lock)
        })();
        let _lock = self.input_preflight(update, preflight)?;
        self.state.topics[index].pending = Some(Pending::ConversationReset {
            sequence: update.sequence,
            project: agent.project.clone(),
            master: self.is_master(agent),
            session: agent.tmux_session_id.clone(),
            window: agent.window.clone(),
            pane: agent.pane.clone(),
            candidate: None,
        });
        self.save()?;
        // The provider's supported /new terminal command resets in-process.
        // The guarded idle submission may reject read-only preflight; every
        // other outcome stays durable and is never submitted a second time.
        let receipt = self.call(
            "send_message",
            json!({
                "id": agent.id, "text": "/new", "require_idle": true,
            }),
        )?;
        if receipt["id"] == agent.id && receipt["submitted"] == false && receipt["rejected"] == true
        {
            self.state.topics[index].pending = None;
            let reason = serde_json::from_value(receipt["reason"].clone())
                .unwrap_or(vendetta_protocol::InputBlockReason::Unavailable);
            self.refuse_input(update, Refusal::Worker(reason))?;
            return self.notice(
                &update.destination,
                &format!(
                    "The conversation was not reset. {}",
                    vendetta_protocol::InputBlockReason::told(&receipt).unwrap_or(reason.message())
                ),
            );
        }
        ensure!(
            receipt["id"] == agent.id && receipt["submitted"] == true,
            "Reset outcome is uncertain; it will not be repeated"
        );
        self.accept_input(update)
    }

    pub(super) fn reset_candidate<'a>(
        &self,
        index: usize,
        agents: &'a [Agent],
    ) -> Option<&'a Agent> {
        let topic = &self.state.topics[index];
        let Some(Pending::ConversationReset {
            project,
            master,
            session,
            window,
            pane,
            candidate,
            ..
        }) = &topic.pending
        else {
            return None;
        };
        let agent = if *master {
            self.master(agents)?
        } else {
            agents
                .iter()
                .find(|agent| agent.process_key == topic.process_key)?
        };
        (agent.project == *project
            && unique(agents, agent)
            && agent.provider == topic.provider
            && agent.process_key == topic.process_key
            && agent.tmux_session_id == *session
            && agent.window == *window
            && agent.pane == *pane
            && !agent.session_id.is_empty()
            && agent.conversation_key != topic.conversation_key
            && agent.conversation_key != agent.process_key
            && candidate
                .as_ref()
                .is_none_or(|key| key == &agent.conversation_key)
            && !topic.deleted
            && !topic.closing
            && !topic.closed
            && !topic.superseded
            && !self.deletion_asked(index)
            && !self.deletion_names(&agent.conversation_key)
            && !self
                .state
                .topics
                .iter()
                .any(|bound| bound.conversation_key == agent.conversation_key)
            && !agents
                .iter()
                .any(|live| live.conversation_key == topic.conversation_key)
            && !agent.question_pending
            && matches!(agent.state, AgentState::Idle | AgentState::Input))
        .then_some(agent)
    }

    pub(super) fn complete_conversation_reset(
        &mut self,
        index: usize,
        agents: &[Agent],
    ) -> Result<()> {
        let Some(agent) = self.reset_candidate(index, agents).cloned() else {
            return Ok(());
        };
        if let Some(Pending::ConversationReset { candidate, .. }) =
            &mut self.state.topics[index].pending
            && candidate.is_none()
        {
            // Pin the first verified new identity before transcript inspection.
            // A second reset or racing switch cannot substitute another session.
            *candidate = Some(agent.conversation_key.clone());
            self.save()?;
        }
        let baseline = self.call("prepare_agent_messages", json!({"id": agent.id}))?;
        ensure!(
            baseline["id"] == agent.id,
            "Agent changed while baselining reset"
        );
        let cursor = baseline["cursor"]
            .as_str()
            .filter(|cursor| bounded(cursor, 8192))
            .context("Invalid conversation reset baseline")?
            .to_owned();
        let fresh = self.discover()?;
        ensure!(
            self.reset_candidate(index, &fresh).is_some_and(|current| {
                current.id == agent.id
                    && current.session_id == agent.session_id
                    && current.conversation_key == agent.conversation_key
            }),
            "Agent changed during reset confirmation; the topic remains blocked"
        );
        let old_key = self.state.topics[index].conversation_key.clone();
        self.handles.remove(&old_key);
        self.synced_titles.remove(&old_key);
        self.archived_names.remove(&old_key);
        self.questions.remove(&old_key);
        self.live_text.remove(&old_key);
        self.delete_confirmations.remove(&old_key);
        let topic = &mut self.state.topics[index];
        topic.hold(&agent);
        topic.cursor = Some(cursor);
        topic.supported = Some(true);
        topic.progress.clear();
        topic.retired_input = None;
        topic.question_id = None;
        topic.question_pending = false;
        // Keep menu receipts so stale keyboards can still be cleared normally.
        topic.running = None;
        topic.control = None;
        topic.latest_reply = None;
        topic.final_reference = None;
        topic.state = Some(agent.state);
        topic.observed_ms = None;
        topic.pending = None;
        // Written now: StateFile marks a failed commit broken; active() then
        // blocks every subsequent control operation until restart loads the
        // durable binding.
        self.save()?;
        self.commit()
    }

    /// The core's own deletion journal, never a caller-chosen directory.
    pub(super) fn deletions(&self) -> Result<Vec<Deletion>> {
        let since = self
            .deletions_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|(generation, _)| *generation);
        let args = since.map_or_else(|| json!({}), |since| json!({"since": since}));
        let reply = self.control.call("deletions_list", args)?;
        if reply.get("unchanged").and_then(Value::as_bool) == Some(true)
            && let Some((_, cached)) = self
                .deletions_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_ref()
        {
            return Ok(cached.clone());
        }
        let requests: Vec<Deletion> = serde_json::from_value(reply["requests"].clone())?;
        if let Some(generation) = reply.get("generation").and_then(Value::as_u64) {
            *self
                .deletions_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                Some((generation, requests.clone()));
        }
        Ok(requests)
    }

    pub(super) fn transition_deletion(
        &mut self,
        id: &str,
        expected: DeletionState,
        next: DeletionState,
    ) -> Result<()> {
        self.commit_durable()?;
        self.control.call(
            "deletions_transition",
            json!({"id":id,"expected":expected,"next":next}),
        )?;
        Ok(())
    }

    pub(super) fn consume_local_deletions(&mut self) -> Result<()> {
        if !self.deletions_due() {
            return Ok(());
        }
        let requests = self.deletions()?;
        // Requests that only wait for an exit or exit proof resume on events.
        let mut settled = true;
        self.local_deletions = withheld(&requests);
        for mut request in requests {
            if !matches!(
                request.state,
                DeletionState::Prepared | DeletionState::Ready | DeletionState::Blocked
            ) {
                continue;
            }
            // Each request names one topic, deleted by its own router; Telegram
            // settles requests for conversations that had none.
            if request.topics.iter().any(|topic| {
                topic.account != self.transport.account()
                    || topic.owner != self.transport.owner()
                    || (!topic.service.is_empty() && topic.service != self.service)
            }) || (request.topics.is_empty()
                && !self.transport.capabilities().settles_unbound_deletions)
            {
                continue;
            }
            // A blocked request whose conversation the worker did delete, its
            // process gone and its history entry with it, still owes its chats:
            // blocked only because a listing still showed the exited process.
            if request.state == DeletionState::Blocked
                && !(request.process_exited && self.deleted_from_history(&request)?)
            {
                continue;
            }
            let agents = self.discover()?;
            if request.state == DeletionState::Prepared {
                if agents.iter().any(|agent| names(&request, agent)) {
                    continue;
                }
                let recovered = self
                    .control
                    .call("deletions_recover_prepared", json!({"id":request.id}))?;
                if recovered["recovered"].as_bool() != Some(true) {
                    continue;
                }
                request.state = DeletionState::Ready;
                // Recovery only succeeds for a process the core proved exited.
                request.process_exited = true;
            }
            let blocked = request.state == DeletionState::Blocked;
            // A listing that still shows its exited process catches up: look
            // again. Anything else that holds a blocked request back settles.
            if !blocked
                || agents
                    .iter()
                    .any(|agent| agent.process_key == request.process_key)
            {
                settled = false;
            }
            let indices: Option<Vec<_>> = request
                .topics
                .iter()
                .map(|reference| {
                    self.state.topics.iter().position(|topic| {
                        topic.conversation_key == request.conversation_key
                            && topic.process_key == request.process_key
                            && topic.provider == request.provider
                            && topic.destination.as_ref() == Some(&reference.destination)
                            && topic.pending.is_none()
                    })
                })
                .collect();
            // Re-ask the core when the listing saw a live process: the check
            // belongs after discovery, as it did when the journal was local.
            let exited = request.process_exited
                || self
                    .deletions()?
                    .iter()
                    .any(|current| current.id == request.id && current.process_exited);
            let safe = exited && !agents.iter().any(|agent| names(&request, agent));
            let Some(indices) = indices.filter(|_| safe) else {
                if !blocked {
                    self.transition_deletion(
                        &request.id,
                        DeletionState::Ready,
                        DeletionState::Blocked,
                    )?;
                }
                continue;
            };
            // Claim before HTTP. A crash after dispatch stays uncertain even when
            // the platform succeeded; neither termination nor deletion is replayed.
            self.transition_deletion(&request.id, request.state, DeletionState::Uncertain)?;
            for index in indices {
                if !self.state.topics[index].deleted {
                    self.delete_bound_topic(index, 0)?;
                    ensure!(
                        self.state.topics[index].deleted,
                        "Local topic deletion was not confirmed"
                    );
                }
            }
            self.transition_deletion(
                &request.id,
                DeletionState::Uncertain,
                DeletionState::Deleted,
            )?;
        }
        self.deletions_settled(settled);
        Ok(())
    }

    /// Whether a deletion of topic `index`'s conversation was asked for elsewhere.
    pub(super) fn deletion_asked(&self, index: usize) -> bool {
        self.deletion_names(&self.state.topics[index].conversation_key)
    }

    /// Whether such a deletion names `key`.
    pub(super) fn deletion_names(&self, key: &str) -> bool {
        self.local_deletions.contains(key)
    }

    pub(super) fn confirm_delete(&mut self, index: usize, sequence: i64) -> Result<()> {
        let topic = &self.state.topics[index];
        let destination = topic
            .destination
            .clone()
            .context("Agent topic is unbound")?;
        let key = topic.conversation_key.clone();
        let process_key = topic.process_key.clone();
        let provider = topic.provider.clone();
        let token = format!("x:{sequence}");
        let place = self.transport.topic_word();
        let mut parts = self.transport.render(
            &format!("Delete this agent and its {place}, including all messages?"),
            Format::Plain,
        )?;
        ensure!(parts.len() == 1, "Invalid deletion confirmation rendering");
        parts[0].payload["reply_markup"] = json!({"inline_keyboard": [[
            {"text": "Yes, delete", "callback_data": format!("{token}:yes")},
            {"text": "No, keep", "callback_data": format!("{token}:no")}
        ]]});
        // Only an acknowledged send is actionable. Memory-only confirmations
        // expire on restart; an uncertain menu can never authorize a mutation.
        self.delete_confirmations.remove(&key);
        if self.personal_destination(&destination) {
            self.notice_parts(&destination, &[])?;
        }
        let message_id = self.delivery()?.send_tracked(&destination, &parts[0])?;
        self.delete_confirmations.insert(
            key.clone(),
            DeleteConfirmation {
                conversation_key: key,
                process_key,
                provider,
                destination,
                message_id,
                token,
            },
        );
        Ok(())
    }

    pub(super) fn delete_callback(&mut self, update: &Incoming) -> Result<()> {
        let callback = update
            .callback
            .as_ref()
            .context("Missing deletion callback")?;
        if callback.data == crate::DELETE_OVER {
            return self.delete_over(update, &callback.id);
        }
        let selected = self
            .delete_confirmations
            .iter()
            .find_map(|(key, confirmation)| {
                (update.authorized
                    && confirmation.destination == update.destination
                    && confirmation.message_id == callback.message_id
                    && (callback.data == format!("{}:yes", confirmation.token)
                        || callback.data == format!("{}:no", confirmation.token)))
                .then(|| key.clone())
            });
        let Some(key) = selected else {
            self.callback_refusal(
                update,
                "This deletion confirmation is expired or invalid. Nothing was deleted.",
            );
            return Ok(());
        };
        // Consume before any remote operation: failed acknowledgments/edits never
        // become authority to retry a destructive operation.
        let confirmation = self.delete_confirmations.remove(&key).unwrap();
        let yes = callback.data.ends_with(":yes");
        self.effect()?.answer_callback(
            &callback.id,
            if yes {
                "Deletion accepted; verifying the exact target."
            } else {
                "Deletion cancelled."
            },
        )?;
        self.effect()?
            .clear_keyboard(&confirmation.destination, &confirmation.message_id)?;
        let message = self.transport.render_progress(if yes {
            "Deletion accepted and in progress. The exact target is being verified; deletion has not yet succeeded."
        } else {
            "Deletion cancelled. The agent and topic were kept."
        })?;
        self.effect()?.edit(
            &confirmation.destination,
            &confirmation.message_id,
            &message,
        )?;
        if self.personal_destination(&confirmation.destination) {
            self.notice_parts(&confirmation.destination, &[])?;
        }
        if !yes {
            return Ok(());
        }
        let index = self
            .state
            .topics
            .iter()
            .position(|topic| {
                topic.conversation_key == confirmation.conversation_key
                    && topic.process_key == confirmation.process_key
                    && topic.provider == confirmation.provider
                    && topic.destination.as_ref() == Some(&confirmation.destination)
                    && !topic.deleted
                    && topic.pending.is_none()
            })
            .context("Deletion confirmation is stale; nothing was deleted")?;
        self.delete_topic(index, update.sequence)
    }

    /// The app's Delete, confirmed there, of a chat whose computer is not known and which is
    /// over: no worker has its conversation, so the chat goes alone.
    fn delete_over(&mut self, update: &Incoming, callback: &str) -> Result<()> {
        let index = self.state.topics.iter().position(|topic| {
            topic.destination.as_ref() == Some(&update.destination)
                && !topic.deleted
                && !topic.superseded
                && topic.pending.is_none()
        });
        let over = |index: &usize| {
            let key = &self.state.topics[*index].conversation_key;
            self.unnamed(*index) && self.ended_already(key).is_some()
        };
        let Some(index) = index.filter(over).filter(|_| update.authorized) else {
            self.callback_refusal(
                update,
                "This chat isn't over any more. Nothing was deleted.",
            );
            return Ok(());
        };
        self.effect()?
            .answer_callback(callback, "Deleting this chat.")?;
        self.delete_topic(index, update.sequence)
    }

    /// Ends the topic's agent, for the owner's `/stop`, typed in the chat
    /// `asked`, which hears why not, or, with none, before its topic is deleted.
    pub(super) fn terminate_topic(
        &mut self,
        index: usize,
        sequence: i64,
        asked: Option<&Destination>,
    ) -> Result<Terminated> {
        let stop = asked.is_some();
        let own = self.state.topics[index].destination.as_ref();
        let destination = asked.or(own).context("Agent topic is unbound")?.clone();
        let agent = match self.terminable(index, stop, &destination) {
            Ok(Ok(agent)) => agent,
            // Nothing was signaled, so nothing is uncertain.
            Ok(Err(why)) => {
                self.notice(&destination, &why)?;
                return Ok(Terminated::Refused);
            }
            Err(error) if sandboxes::refused(&error).is_some() => return Err(error),
            Err(error) => {
                self.active()?;
                // What waits must not go once the agents are listed again.
                let dropped = if stop && self.unlisted(&error) {
                    let key = self.state.topics[index].conversation_key.clone();
                    self.drop_waiting(&key)?
                } else {
                    None
                };
                let dropped = dropped.map_or(String::new(), |dropped| format!(" {dropped}"));
                self.notice(
                    &destination,
                    &format!("The agent could not be checked, so it was not ended: {error}. Try again shortly.{dropped}"),
                )?;
                return Ok(Terminated::Refused);
            }
        };
        let Some(agent) = agent else {
            return Ok(Terminated::Exited {
                continues: None,
                kept: true,
            });
        };
        if self.state.topics[index].process_key != agent.process_key {
            self.bind_process(index, &agent);
        }
        let before = self.state.topics[index]
            .pending
            .replace(Pending::Terminate {
                sequence,
                delete: !stop,
                // Only a deletion asks, and an older version can't read it.
                kept: !stop && agent.kept,
            });
        self.save()?;
        // Told already, from elsewhere: `settle_exits` finishes it.
        if waiting::stopping(&agent) {
            return Ok(Terminated::Stopping { continues: None });
        }
        let guard_state = self.transport.capabilities().stop_guards_state;
        let receipt = self.call(
            "close_agent",
            json!({"id": agent.id, "guard_state": guard_state}),
        )?;
        if receipt["id"] == agent.id
            && receipt["terminated"] == false
            && receipt["rejected"] == true
        {
            self.state.topics[index].pending = before;
            self.save()?;
            self.notice(&destination, "Agent shutdown was rejected because its exact target could not be safely controlled. The conversation and topic were preserved.")?;
            return Ok(Terminated::Refused);
        }
        let continues = receipt["continues"].as_str().map(str::to_owned);
        // Signaled, and not seen to exit yet: `settle_exits` finishes it.
        if receipt["id"] == agent.id && receipt["stopping"] == true {
            return Ok(Terminated::Stopping { continues });
        }
        ensure!(
            receipt["id"] == agent.id && receipt["terminated"] == true,
            "Agent termination outcome is uncertain; the conversation and topic were preserved"
        );
        self.state.topics[index].pending = None;
        self.save()?;
        Ok(Terminated::Exited {
            continues,
            kept: agent.kept,
        })
    }

    /// The topic's agent, when it may be ended now; none when it has exited
    /// already. Otherwise why not, for its chat: nothing was signaled.
    fn terminable(
        &mut self,
        index: usize,
        stop: bool,
        destination: &Destination,
    ) -> Result<std::result::Result<Option<Agent>, String>> {
        let topic = &self.state.topics[index];
        ensure!(!topic.deleted, "its chat was deleted");
        let again = if stop { "/stop" } else { "/delete" };
        // A send under way settles by itself, and a resume's first prompt that is
        // held here never went: a stop goes past both.
        let passes = stop
            && (self.resume_held(index)
                || matches!(topic.pending, Some(Pending::Input { sequence })
                    if self.sending_pending_sequence(sequence)));
        if topic.pending.is_some() && !passes {
            return Ok(Err(format!(
                "Something sent to the agent earlier is not settled, so it was not ended. Send {again} again shortly."
            )));
        }
        let key = topic.conversation_key.clone();
        // A resumed agent is bound once its first message goes, which waits.
        let process_key = if self.resume_held(index) {
            self.held_prompts[&key].process_key.clone()
        } else {
            topic.process_key.clone()
        };
        let provider = topic.provider.clone();
        let agents = self.discover()?;
        let matches: Vec<_> = agents
            .iter()
            .filter(|agent| agent.conversation_key == key)
            .collect();
        if matches.len() > 1 {
            return Ok(Err(
                "More than one agent runs this conversation, so none was ended. End them in the terminal."
                    .into(),
            ));
        }
        let Some(agent) = matches.first().map(|agent| (*agent).clone()) else {
            // The process may run another conversation since: this chat can
            // then be deleted without it, but not stop it.
            match agents.iter().find(|agent| agent.process_key == process_key) {
                Some(agent) if agent.session_id.is_empty() => {
                    return Ok(Err(format!(
                        "Which conversation the agent runs cannot be read now, so it was not ended. Send {again} again shortly."
                    )));
                }
                Some(_) if stop => {
                    return Ok(Err("The agent runs another conversation now, so it was not ended. Send /stop in that one's chat.".into()));
                }
                Some(_) => return Ok(Ok(None)),
                None => {}
            }
            if self.unnamed(index) {
                // Every computer that could have it said it is gone.
                if self.ended_already(&key).is_some() {
                    return Ok(Ok(None));
                }
                let sentence = self.unnamed_sentence();
                return Ok(Err(format!("The agent was not ended. {sentence}.")));
            }
            let history = self.call("list_history", json!({"conversation_key": key}))?;
            let recorded = history["entries"].as_array().is_some_and(|entries| {
                entries.iter().any(|entry| {
                    entry["conversation_key"] == key
                        && entry["process_key"] == process_key
                        && entry["provider"] == provider
                        && entry["exited"] == true
                })
            });
            // A conversation its history no longer has, as one whose project
            // was removed: the core still has to prove its exact process gone.
            if !recorded && !self.control.process_gone(&process_key).gone {
                if !stop && names::holder(&self.state.topics[index]).is_some() {
                    return self.delete_there(&key);
                }
                return Ok(Err(format!(
                    "The agent is not listed now, and nothing confirms that it exited, so this chat was kept. Send {again} again shortly."
                )));
            }
            return Ok(Ok(None));
        };
        if !unique(&agents, &agent)
            || agent.process_key != process_key
            || agent.provider != provider
        {
            return Ok(Err(format!(
                "Another agent runs this chat's conversation now, so it was not ended. Send {again} again once this chat shows it."
            )));
        }
        // Already ending: what comes after is decided once it has exited.
        if waiting::stopping(&agent) {
            if self.control.process_gone(&process_key).ended == Some(EndedBy::Restarted) {
                return Ok(Err(format!(
                    "The agent is restarting, so it was not ended. Send {again} again shortly."
                )));
            }
            return Ok(Ok(Some(agent)));
        }
        if self.transport.capabilities().stop_guards_state {
            // An approval lets no stop end the agent, but one drops what waits.
            if agent.state == AgentState::Approval {
                let dropped = if stop { self.drop_waiting(&key)? } else { None };
                let then =
                    dropped.unwrap_or_else(|| format!("Answer it, then send {again} again."));
                return Ok(Err(format!(
                    "The agent waits on an approval, so it was not ended. {then}"
                )));
            }
            // A card its terminal cannot be read behind may be closed.
            let open = match self.question_state(&agent) {
                Ok(state) => state.question.is_some() && !state.unread,
                Err(_) if self.terminal_holds(&key) => false,
                Err(error) => return Err(error),
            };
            // The chat was told a stop drops what waits on it: so it does,
            // even one refused below.
            if stop
                && self.unread_held.get(&key) == Some(&None)
                && let Some(dropped) = self.drop_waiting(&key)?
            {
                self.notice(destination, &dropped)?;
            }
            if open || agent.question_pending {
                return Ok(Err(format!(
                    "The agent waits on a question, so it was not ended. Answer or cancel it, then send {again} again."
                )));
            }
            if agent.state == AgentState::Unknown {
                return Ok(Err(format!(
                    "What the agent does now is unknown, so it was not ended. Send {again} again shortly."
                )));
            }
        }
        // Capture the live conversation's restorable metadata before exit.
        self.call("list_history", json!({}))?;
        Ok(Ok(Some(agent)))
    }

    /// Has another computer, which lists none of it now, delete its conversation `key`: at once, or
    /// once it is back. What the chat is told when it is not gone.
    fn delete_there(&mut self, key: &str) -> Result<std::result::Result<Option<Agent>, String>> {
        let reply = match self.call("delete_agent", json!({"agent": key})) {
            Ok(reply) => reply,
            Err(error) => match sandboxes::refused(&error) {
                Some(why) => return Ok(Err(why.to_string())),
                None => return Err(error),
            },
        };
        if reply["deleted"] == true {
            return Ok(Ok(None));
        }
        if reply["deletion"].is_object() {
            self.reread_waiting_deletions();
            let waits = serde_json::from_value(reply["deletion"].clone())?;
            let waits = crate::app_wire::deletion_from_info(waits);
            let says = waits.says();
            return Ok(Err(match waits.state {
                crate::app_wire::DeletionState::Waits => {
                    format!("{says}. Until then /undelete takes it back.")
                }
                _ => format!("{says}."),
            }));
        }
        let why = reply["reason"].as_str().unwrap_or("It was refused");
        Ok(Err(format!("{why}. Nothing was deleted.")))
    }

    /// `/undelete`: the owner keeps a chat after all whose deletion waits for its computer.
    pub(super) fn undelete_command(&mut self, destination: &Destination) -> Result<()> {
        let bound = |topic: &&Topic| {
            topic.destination.as_ref() == Some(destination) && !topic.deleted && !topic.superseded
        };
        let key = self.state.topics.iter().find(bound);
        let Some(key) = key.map(|topic| topic.conversation_key.clone()) else {
            return self.notice(
                destination,
                "Use /undelete inside an agent's topic. Nothing was changed.",
            );
        };
        self.reread_waiting_deletions();
        if !self.waiting_deletions().contains_key(&key) {
            return self.notice(destination, "No deletion of this chat waits.");
        }
        let said = match self.call("take_back_deletion", json!({"agent": key})) {
            Ok(answer) if answer["taken_back"] == true => "This chat stays.".to_owned(),
            Ok(answer) => {
                let why = answer["reason"].as_str().unwrap_or("It was refused");
                format!("{why}, so it can't be taken back.")
            }
            Err(error) => format!("It was not taken back ({}).", crate::diagnostic(&error)),
        };
        self.reread_waiting_deletions();
        self.notice(destination, &said)
    }

    /// Whether the worker's history no longer holds the request's process
    /// in its conversation: the deletion itself was carried out.
    fn deleted_from_history(&mut self, request: &Deletion) -> Result<bool> {
        let history = self.call(
            "list_history",
            json!({"conversation_key": request.conversation_key}),
        )?;
        Ok(!history["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|entry| {
                entry["conversation_key"] == request.conversation_key.as_str()
                    && entry["process_key"] == request.process_key.as_str()
            }))
    }

    pub(super) fn delete_topic(&mut self, index: usize, sequence: i64) -> Result<()> {
        match self.terminate_topic(index, sequence, None)? {
            Terminated::Refused => Ok(()),
            Terminated::Exited { kept, .. } => {
                let done = self.delete_exited(index, sequence, !kept);
                // Its worker went before it was asked to delete anything.
                match done.as_ref().err().and_then(sandboxes::refused) {
                    Some(why) => self.not_deleted(index, &why.to_string()),
                    None => done,
                }
            }
            Terminated::Stopping { continues } => {
                let topic = &self.state.topics[index];
                let key = topic.conversation_key.clone();
                let destination = topic
                    .destination
                    .clone()
                    .context("Agent topic is unbound")?;
                let mut said = "The agent was told to stop and is still stopping. This chat and its conversation are deleted once it has exited.".to_owned();
                for more in [self.drop_waiting(&key)?, continues].into_iter().flatten() {
                    said += &format!(" {more}");
                }
                self.notice(&destination, &said)
            }
        }
    }

    /// Deletes the topic and conversation of an agent that has exited, and
    /// drops what still waited for it. With `unless_kept` one the owner keeps
    /// by now stays: they marked it after they asked.
    pub(super) fn delete_exited(
        &mut self,
        index: usize,
        sequence: i64,
        unless_kept: bool,
    ) -> Result<()> {
        let key = self.state.topics[index].conversation_key.clone();
        self.drop_waiting(&key)?;
        // The owner's /delete deletes the conversation as the chooser's x
        // does: its history entry, and through each router's deletion
        // request every topic and chat bound to it, this one included.
        match self.delete_conversation(index, sequence, unless_kept)? {
            Conversation::Deleted => Ok(()),
            Conversation::Runs => self.kept_running(index),
            Conversation::Refused(why) => self.not_deleted(index, &why),
            Conversation::Waits(says) => {
                self.reread_waiting_deletions();
                let said =
                    format!("The agent has stopped. {says}. Until then /undelete takes it back.");
                self.kept(index, &said)
            }
            Conversation::Unrecorded => self.delete_bound_topic(index, sequence),
        }
    }

    /// Ends a deletion whose conversation another process runs now: both stay.
    pub(super) fn kept_running(&mut self, index: usize) -> Result<()> {
        self.kept(index, "The agent exited, but its conversation already runs again, so nothing was deleted. Send /delete again to delete it.")
    }

    /// Ends a deletion refused with `why` once its agent had stopped.
    fn not_deleted(&mut self, index: usize, why: &str) -> Result<()> {
        let why = why.trim_end_matches('.');
        self.kept(
            index,
            &format!("The agent has stopped, but nothing was deleted: {why}. Send /delete again to delete it."),
        )
    }

    /// Ends a deletion that deleted nothing, saying why in its chat.
    fn kept(&mut self, index: usize, why: &str) -> Result<()> {
        self.state.topics[index].pending = None;
        self.save()?;
        let destination = self.state.topics[index]
            .destination
            .clone()
            .context("Agent topic is unbound")?;
        self.notice(&destination, why)
    }

    /// Deletes the topic's exited conversation, unless another process runs it
    /// now: through the worker's own confirmed history deletion, or, another
    /// worker's, through that worker's. A failed deletion is never retried.
    fn delete_conversation(
        &mut self,
        index: usize,
        sequence: i64,
        unless_kept: bool,
    ) -> Result<Conversation> {
        let topic = &self.state.topics[index];
        let (key, process_key) = (topic.conversation_key.clone(), topic.process_key.clone());
        // Its exit reaches the history with the worker's next scan.
        let deadline = Instant::now() + DELETE_HISTORY_WAIT;
        let id = loop {
            let history = self.call("list_history", json!({"conversation_key": key}))?;
            let entries = history["entries"].as_array().cloned().unwrap_or_default();
            let ours = |entry: &&Value| entry["conversation_key"] == key.as_str();
            if runs_again(&entries, &key, &process_key) {
                return Ok(Conversation::Runs);
            }
            // Its process went on to another conversation, as after `/clear`: that one stays.
            let went_on = (history["recorded"].as_array().into_iter().flatten())
                .any(|recorded| recorded["conversation_key"] == key.as_str());
            if went_on && entries.iter().any(|entry| ours(&entry)) {
                break None;
            }
            let live = entries
                .iter()
                .filter(ours)
                .any(|entry| entry["exited"] != true);
            let exited = entries.iter().filter(ours).find(|entry| {
                entry["exited"] == true && entry["process_key"] == process_key.as_str()
            });
            if let (false, Some(entry)) = (live, exited) {
                break entry["id"].as_str().map(str::to_owned);
            }
            if Instant::now() >= deadline {
                // Its exit is not known, but whether it is kept by now is.
                if unless_kept && entries.iter().filter(ours).any(|its| its["kept"] == true) {
                    let why = "It is kept; stop keeping it first";
                    return Ok(Conversation::Refused(why.to_owned()));
                }
                break None;
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        let Some(id) = id else {
            return Ok(Conversation::Unrecorded);
        };
        let elsewhere = vendetta_protocol::worker_identity(&key).is_some();
        let (method, mut args) = if elsewhere {
            ("delete_agent", json!({"agent": key, "exited": true}))
        } else {
            let planned = match self.call("plan_history_deletion", json!({"id": id})) {
                Ok(planned) => planned,
                Err(_) if self.resumed_meanwhile(&key, &process_key)? => {
                    return Ok(Conversation::Runs);
                }
                // Another Delete took it first, and its request takes this chat.
                Err(_) if self.deleted_meanwhile(&key).unwrap_or(false) => {
                    self.state.topics[index].pending = None;
                    self.save()?;
                    return Ok(Conversation::Deleted);
                }
                // Whether it is kept by now is looked at only as it is deleted.
                Err(error) if unless_kept => return Ok(Conversation::Refused(error.to_string())),
                Err(_) => return Ok(Conversation::Unrecorded),
            };
            ("delete_history", json!({"plan": planned["plan"]}))
        };
        if unless_kept {
            args["unless_kept"] = json!(true);
        }
        // A late deletion's intent ends here; the claim explains an
        // interruption from now on, as it does for a direct /delete.
        let topic = &mut self.state.topics[index];
        if matches!(topic.pending, Some(Pending::Terminate { .. })) {
            topic.pending = None;
            let destination = topic
                .destination
                .clone()
                .context("Agent topic is unbound")?;
            self.state.update = Some(UpdateClaim {
                sequence,
                destination,
            });
            self.save()?;
        }
        match self.call(method, args) {
            Ok(reply) if !elsewhere || reply["deleted"] == true => Ok(Conversation::Deleted),
            Ok(reply) if reply["rejected"] == true => {
                Ok(if self.resumed_meanwhile(&key, &process_key)? {
                    Conversation::Runs
                } else {
                    let why = reply["reason"].as_str().unwrap_or("Refused");
                    Conversation::Refused(why.to_owned())
                })
            }
            // Its computer went off meanwhile: nothing is deleted yet.
            Ok(reply) if reply["deletion"].is_object() => {
                let waits = serde_json::from_value(reply["deletion"].clone())?;
                Ok(Conversation::Waits(
                    crate::app_wire::deletion_from_info(waits).says(),
                ))
            }
            Ok(_) => Err(anyhow::anyhow!(UNCERTAIN)),
            Err(_) if matches!(self.resumed_meanwhile(&key, &process_key), Ok(true)) => {
                Ok(Conversation::Runs)
            }
            // Its worker has no record of it, as when this one's has no plan.
            Err(error) if elsewhere && super::delivery_diagnostics::unknown_agent(&error) => {
                Ok(Conversation::Unrecorded)
            }
            Err(error) => match sandboxes::refused(&error) {
                Some(why) => Ok(Conversation::Refused(why.to_string())),
                None => Err(error.context(UNCERTAIN)),
            },
        }
    }

    /// Whether a deletion of the conversation is on its way or done, and its history went.
    fn deleted_meanwhile(&mut self, key: &str) -> Result<bool> {
        let requests = self.deletions()?;
        let its = requests.iter().find(|request| {
            request.conversation_key == key && request.state != DeletionState::Blocked
        });
        its.map_or(Ok(false), |request| self.deleted_from_history(request))
    }

    fn resumed_meanwhile(&mut self, key: &str, process_key: &str) -> Result<bool> {
        let history = self.call("list_history", json!({"conversation_key": key}))?;
        let entries = history["entries"]
            .as_array()
            .context("History is unavailable")?;
        Ok(runs_again(entries, key, process_key))
    }

    pub(super) fn delete_bound_topic(&mut self, index: usize, sequence: i64) -> Result<()> {
        let destination = self.state.topics[index]
            .destination
            .clone()
            .context("Agent topic is unbound")?;
        let key = self.state.topics[index].conversation_key.clone();
        self.state.topics[index].pending = Some(Pending::DeleteTopic { sequence });
        self.save()?;
        self.active()?;
        self.effect()?.delete_topic(&destination).map_err(|_| {
            anyhow::anyhow!("Topic deletion outcome is uncertain; it will not be replayed")
        })?;
        let topic = &mut self.state.topics[index];
        topic.deleted = true;
        topic.closed = true;
        topic.closing = false;
        topic.pending = None;
        topic.forget_delivery();
        topic.progress.clear();
        topic.running = None;
        topic.question_id = None;
        topic.question_pending = false;
        topic.question_menus.clear();
        self.questions.remove(&key);
        self.handles.remove(&key);
        self.synced_titles.remove(&key);
        self.archived_names.remove(&key);
        self.live_text.remove(&key);
        self.state.update = None;
        self.save()
    }
}

const UNCERTAIN: &str = "Conversation deletion outcome is uncertain; it will not be replayed";

/// What became of the conversation of a topic to delete.
enum Conversation {
    /// Its history went, and its deletion request takes the topic.
    Deleted,
    /// Another process runs it: nothing was deleted.
    Runs,
    /// Its worker deleted nothing, and why.
    Refused(String),
    /// Its computer went off: it waits for that, in the owner's words.
    Waits(String),
    /// The history has no exit of it, or no plan to delete it: the topic
    /// goes alone.
    Unrecorded,
}

/// Whether the history has a process other than `process_key` running the
/// conversation `key`.
pub(super) fn runs_again(entries: &[Value], key: &str, process_key: &str) -> bool {
    entries.iter().any(|entry| {
        entry["conversation_key"] == key
            && entry["exited"] == false
            && entry["process_key"] != process_key
    })
}

/// How ending a topic's agent went.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Terminated {
    /// It was not signaled; its topic was told why.
    Refused,
    /// It exited; `continues` is why what it was doing goes on without it, and
    /// `kept` whether it was kept when that was asked.
    Exited {
        continues: Option<String>,
        kept: bool,
    },
    /// It was signaled and still runs; its topic waits for it to exit.
    /// `continues` as for an exit.
    Stopping { continues: Option<String> },
}

/// The conversations no chat may be made for: each with a deletion still under
/// way. A finished deletion whose process is gone withholds nothing, so the
/// conversation resumed later gets a new chat; its deleted topic stays deleted.
pub(super) fn withheld(requests: &[Deletion]) -> std::collections::HashSet<String> {
    requests
        .iter()
        .filter(|request| !(request.state == DeletionState::Deleted && request.process_exited))
        .map(|request| request.conversation_key.clone())
        .collect()
}

/// Whether `agent` runs what `request` deletes.
fn names(request: &Deletion, agent: &Agent) -> bool {
    agent.conversation_key == request.conversation_key || agent.process_key == request.process_key
}
