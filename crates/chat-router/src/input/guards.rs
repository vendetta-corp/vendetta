//! Exact-agent guards, snapshot reads, `/photo`, `/stop`, and baselining before submission.

use super::super::*;
use super::{Command, Target, done};

impl Router {
    /// The exact agent, through every guard before anything is sent to it.
    pub(in super::super) fn input_agent(
        &mut self,
        update: &Incoming,
        initial: Option<&Agent>,
        input: &Command,
        target: &Target,
    ) -> Result<Option<Agent>> {
        let text = input.text.as_ref();
        let command = input.command;
        let slash = input.slash;
        let queue = input.queue;
        let photo_path = input.photo_path;
        let root = target.root;
        let key = target.key.clone();
        let index = target.index;
        let ordinary_prompt = target.ordinary_prompt;
        if command == Some("/stop")
            && self.held_prompts.get(&key).is_some_and(|held| held.not_yet)
            && !self.runs(&key)
            && let Some(dropped) = self.drop_waiting(&key)?
        {
            self.accept_input(update)?;
            return done(self.notice(&update.destination, &dropped));
        }
        let restore_prompt = ordinary_prompt && self.state.topics[index].session_known;
        if restore_prompt && initial.is_none() {
            let ended = self.ended_target(index, update).map_err(waiting::unsent);
            if ended
                .as_ref()
                .is_err_and(|error| waiting::passes(error).is_some())
            {
                return ended;
            }
            if let Some(agent) = self.input_preflight(update, ended)? {
                if self.state.topics[index].cursor.is_none()
                    && self.state.topics[index].pending.is_none()
                {
                    // What it answers now is told from what it said before.
                    let _ = self.drain(index, &agent);
                }
                return Ok(Some(agent));
            }
        }
        if restore_prompt && initial.is_none() && self.restarting(index) {
            let process = self.state.topics[index].process_key.clone();
            return done(self.hold_for_exit(update, &key, &process));
        }
        let agent =
            if restore_prompt {
                match self
                    .prompt_target(
                        index,
                        update.sequence,
                        crate::timer("RESUME_READY", Duration::from_secs(30)),
                        update
                            .album_target
                            .as_ref()
                            .map(|(_, process)| process.as_str()),
                    )
                    .map_err(waiting::unsent)
                {
                    Ok(agent) => agent,
                    Err(error) if error.is::<idle_timeout::ResumeNotReady>() => {
                        let process = error.downcast::<idle_timeout::ResumeNotReady>().unwrap().0;
                        return done(self.hold_resume_prompt(update, &key, process));
                    }
                    Err(error) if self.unlisted(&error) => {
                        return self.input_preflight(update, Err(error));
                    }
                    // It waits (`release_known`).
                    Err(error) if waiting::passes(&error).is_some() => return Err(error),
                    Err(error) => return done(self.rejected_by(
                        update,
                        Refusal::ResumeFailed,
                        &error,
                        &format!(
                            "Nothing was submitted and this prompt will not be replayed. {error}"
                        ),
                    )),
                }
            } else {
                let target = self.target(&key, root && initial.is_none());
                if let Err(error) = &target
                    && !self.unlisted(error)
                    && update.media_group_id.is_some()
                {
                    return done(self.rejected_input(
                        update,
                        Refusal::AgentChanged,
                        "The album's bound agent changed or is unavailable. Nothing was submitted.",
                    ));
                }
                self.input_preflight(update, target)?
            };
        if update.album_target.as_ref().is_some_and(|(key, process)| {
            *key != agent.conversation_key || (!restore_prompt && *process != agent.process_key)
        }) {
            return done(self.rejected_input(
                update,
                Refusal::AgentChanged,
                "The agent bound when album collection began has changed. Nothing was submitted.",
            ));
        }
        if let Some(expected) = initial {
            ensure!(
                agent.id == expected.id
                    && agent.process_key == expected.process_key
                    && agent.conversation_key == expected.conversation_key,
                "Initial prompt agent was replaced"
            );
        }
        if queue && !self.has(agent.provider.as_str(), Capability::QueuesPrompts) {
            return done(self.rejected_input(
                update,
                Refusal::Queue,
                "This agent does not queue prompts. Use /queue inside the topic of one that does; nothing was sent.",
            ));
        }
        if command == Some("/status") {
            let checked = self.call(
                "read_agent",
                json!({"id":agent.id,"lines":1,"check_input":true}),
            )?;
            ensure!(
                checked["id"] == agent.id && checked["untrusted"] == true,
                "Stale agent input inspection"
            );
            let ready = checked["input_ready"]
                .as_bool()
                .context("Invalid agent input readiness")?;
            let reason = serde_json::from_value::<vendetta_protocol::InputBlockReason>(
                checked["input_blocked_reason"].clone(),
            )
            .unwrap_or(vendetta_protocol::InputBlockReason::Unavailable);
            if !ready
                && reason == vendetta_protocol::InputBlockReason::QuestionPending
                && self.sync_question(index, &agent, false)?
            {
                return done(if self.questions.contains_key(&key) {
                    self.show_question(&key, &update.destination)
                } else {
                    self.notice(
                        &update.destination,
                        "A structured question is pending; answer it in the provider terminal.",
                    )
                });
            }
            if !ready {
                return done(self.notice(
                    &update.destination,
                    &format!("Remote input is blocked. {}", reason.message()),
                ));
            }
            ensure!(
                checked["input_blocked_reason"].is_null(),
                "Contradictory agent input readiness"
            );
            let idle = self.idle_agent_reason(&agent);
            return done(self.notice(
                &update.destination,
                &format!("{}\n{idle}", agent_status(&agent)),
            ));
        }
        // Only `/read` needs the terminal: whether input can go is for
        // send_message to say, which reads the screen where it is typed.
        if command == Some("/read") {
            let snapshot = self.read_snapshot(&agent);
            let snapshot = self.input_preflight(update, snapshot)?;
            return done(self.notice(&update.destination, &format!("Terminal snapshot (untrusted; read-only, not a completed assistant reply):\n{}", if snapshot.is_empty() { "(empty)" } else { &snapshot })));
        }
        let current = self.target(&key, root && initial.is_none());
        let current = self.input_preflight(update, current)?;
        if current.id != agent.id
            || current.process_key != agent.process_key
            || current.conversation_key != agent.conversation_key
        {
            return done(self.rejected_input(
                update,
                Refusal::AgentChanged,
                "Agent changed while reading. Nothing was sent; inspect /status before retrying.",
            ));
        }
        if let Some(raw) = photo_path {
            let raw = raw.trim();
            ensure!(!raw.is_empty() && raw.len() <= 4096, "Invalid photo path");
            let path = if raw.starts_with('"') {
                PathBuf::from(
                    serde_json::from_str::<String>(raw).context("Invalid quoted photo path")?,
                )
            } else {
                PathBuf::from(raw)
            };
            let path = if path.is_absolute() {
                path
            } else {
                ensure!(
                    current.cwd.is_absolute(),
                    "Relative photo needs the agent's exact working directory"
                );
                current.cwd.join(path)
            };
            // Read where its agent runs: in its sandbox, or on its worker
            // when this router's disk is not that worker's.
            let image = if current.sandbox.is_some() || self.files_unreachable(&current) {
                self.agent_photo(&current, &path)?
            } else {
                Image::read(&path)?
            };
            let sent = self.say(&update.destination, |transport| {
                transport.send_image(&update.destination, &image, None)
            })?;
            return done(match sent {
                Some(_) => Ok(()),
                None => self.notice(
                    &update.destination,
                    "The photo may not have arrived. Send /photo again if you don't see it.",
                ),
            });
        }
        // A Stop or restart from elsewhere is ending it: nothing reaches it now.
        if waiting::stopping(&current) && initial.is_none() {
            // Held, a reset would go as a prompt.
            let message = command != Some("/stop")
                && !commands::new_command(text)
                && self.holds_behind_approval(index, update);
            // The process a restart brings takes any message.
            let restarted = self.control.process_gone(&current.process_key).ended
                == Some(vendetta_protocol::rpc::agents::EndedBy::Restarted);
            let restores = if message && restarted {
                Ok(())
            } else {
                self.restores(index, message && ordinary_prompt, queue && !root)
            };
            return done(self.input_while_stopping(update, &current, restores));
        }
        if current.state == AgentState::Approval {
            if command == Some("/stop") {
                // It ends no turn here, but drops what waits, as with a dialog.
                if let Some(dropped) = self.drop_waiting(&key)? {
                    return done(self.notice(
                        &update.destination,
                        &format!(
                            "The agent waits on an approval; no interrupt was sent. {dropped}"
                        ),
                    ));
                }
            }
        } else if current.state == AgentState::Unknown && command == Some("/stop") {
            return done(self.hold_stop(update, &current));
        }
        // Whatever the agent does, it goes to its worker, and waits there saved.
        let saved =
            initial.is_none() && (command.is_none() || queue) && self.goes_saved(update, &current);
        if command != Some("/stop") && !saved && self.hold_behind_state(index, update, &current)? {
            return Ok(None);
        }
        if !saved && matches!(current.state, AgentState::Approval | AgentState::Unknown) {
            let (reason, why) = if current.state == AgentState::Approval {
                (Refusal::Approval, status(current.state))
            } else {
                (
                    Refusal::UnknownState,
                    "What the agent is doing is not known this moment. Nothing was sent; send it again shortly.",
                )
            };
            return done(self.rejected_input(update, reason, why));
        }
        if command == Some("/stop") {
            let running = current.state == AgentState::Running;
            let waiting = self.held_prompts.get(&key);
            // Nothing else drops what a terminal holds in a chat with no
            // Cancel on its messages.
            let dropped = if waiting.is_some_and(|held| held.wait.stop_drops)
                || (!running
                    && (self.terminal_holds(&key)
                        || self.saved_waiting(&key) > 0
                        || self.spoken_pending(&update.destination)))
            {
                self.drop_waiting(&key)?
            } else {
                None
            };
            if !running {
                let idle = "Agent is not running; no interrupt was sent.";
                return done(self.notice(
                    &update.destination,
                    &dropped.map_or(idle.to_owned(), |dropped| format!("{idle} {dropped}")),
                ));
            }
            if let Err(error) = self.interrupt(index, update.sequence, &current) {
                let Some(why) = error.downcast_ref().copied() else {
                    // Whether it was interrupted is said as for any lost answer.
                    if let Some(dropped) = dropped {
                        let _ = self.notice(&update.destination, &dropped);
                    }
                    return Err(error);
                };
                let dropped = dropped.map_or(String::new(), |dropped| format!(" {dropped}"));
                return done(self.rejected_input(
                    update,
                    Refusal::Worker(why),
                    &format!("{}{dropped}", not_interrupted(why)),
                ));
            }
            let waits = match self.held_prompts.get(&key).map_or(0, |held| held.len())
                + self.saved_waiting(&key)
            {
                _ if self.spoken_pending(&update.destination) => {
                    " What you sent by voice is still transcribed and then goes; /stop once the agent is idle drops it."
                }
                held if held == 0 || !self.terminal_holds(&key) => "",
                1 => {
                    " Your message still waits for its terminal; /stop once the agent is idle drops it."
                }
                _ => {
                    " Your messages still wait for its terminal; /stop once the agent is idle drops them."
                }
            };
            return done(self.notice(
                &update.destination,
                &format!(
                    "Interrupt sent. This does not approve any terminal prompt.{waits}{}",
                    dropped.map_or(String::new(), |dropped| format!(" {dropped}"))
                ),
            ));
        }
        if slash {
            self.back_from_left(&key, update);
            let pending = match self.sync_question(index, &current, false) {
                // Its sandbox does not answer now: it is asked again before what is saved is given.
                Err(error)
                    if saved
                        && crate::router::sandboxes::refused(&error)
                            .is_some_and(|refused| refused.unanswered) =>
                {
                    Ok(false)
                }
                pending => pending,
            };
            let question = self.input_preflight(update, pending)? || current.question_pending;
            // What is typed waits behind a card of the terminal, as a message does.
            if question && self.dialogs.contains_key(&key) && !saved {
                return done(self.hold_behind_question(update, &current));
            }
            if question && !(saved && self.dialogs.contains_key(&key)) {
                self.rejected_input(
                    update,
                    Refusal::QuestionOpen, "Resolve the current native question before sending a slash command. Nothing was sent.",
                )?;
                return done(self.reshow_question(index, &current, &update.destination));
            }
        }
        if initial.is_some() {
            let inspection = self.question_state(&current);
            let inspection = self.input_preflight(update, inspection)?;
            if current.question_pending
                || (inspection.question.is_some() && !self.goes_past_card(&current, update))
            {
                // One opened as what waited was tried again: it waits on.
                if self.retries(&key, update) {
                    return done(self.hold_behind_question(update, &current));
                }
                self.rejected_input(update, Refusal::QuestionOpen, "A provider question is active. The first message was not submitted; resolve it in the terminal.")?;
                return done(self.reshow_question(index, &current, &update.destination));
            }
        } else if saved && !slash {
            // The question's card shows all the same.
            self.back_from_left(&key, update);
            let _ = self.sync_question(index, &current, false);
        } else if !slash && self.question_update(index, &current, update)? {
            return Ok(None);
        }
        if text.len() > 65536
            || text
                .chars()
                .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
        {
            return done(self.rejected_input(update, Refusal::InvalidText, "Your message was not sent: use at most 65536 UTF-8 bytes and no control characters other than tabs/newlines."));
        }
        let baseline = (|| -> Result<bool> {
            // Establish a baseline before accepting a prompt, so its response cannot be mistaken for startup history.
            // With no conversation yet, this prompt starts one, read from its start.
            let starts = current.session_id.is_empty()
                && self.has(current.provider.as_str(), Capability::PluginTranscripts);
            if self.has(current.provider.as_str(), Capability::Transcripts)
                && !starts
                && self.state.topics[index].cursor.is_none()
            {
                if root && self.master_start {
                    let baseline =
                        self.call("prepare_agent_messages", json!({"id": current.id}))?;
                    ensure!(
                        baseline["id"] == current.id,
                        "Master changed while baselining"
                    );
                    let cursor = baseline["cursor"]
                        .as_str()
                        .filter(|cursor| bounded(cursor, 8192))
                        .context("Invalid Master reply baseline")?;
                    self.state.topics[index].cursor = Some(cursor.into());
                    self.save()?;
                } else {
                    self.drain(index, &current)?;
                }
                ensure!(
                    self.state.topics[index].cursor.is_some(),
                    "Agent transcript is not ready; input was not sent"
                );
                let fresh = self.target(&key, root && initial.is_none())?;
                // An approval opened meanwhile, or its state is not known now: it waits.
                if fresh.id == current.id
                    && fresh.process_key == current.process_key
                    && fresh.conversation_key == current.conversation_key
                    && !saved
                    && self.hold_behind_state(index, update, &fresh)?
                {
                    return Ok(true);
                }
                ensure!(
                    fresh.id == current.id
                        && fresh.process_key == current.process_key
                        && fresh.conversation_key == current.conversation_key
                        && (saved
                            || !fresh.question_pending
                                && matches!(
                                    fresh.state,
                                    AgentState::Idle | AgentState::Input | AgentState::Running
                                )),
                    "Agent changed while baselining; input was not sent"
                );
            }
            Ok(false)
        })();
        if self.input_preflight(update, baseline)? {
            return Ok(None);
        }
        // A Retry goes only to the exact agent its voice was for.
        if let Some(expected) = &update.expected_agent
            && (current.id != expected.0
                || current.process_key != expected.1
                || current.conversation_key != expected.2)
        {
            return done(self.rejected_input(update, Refusal::RetryAgentGone, RETRY_AGENT_GONE));
        }
        // Voice is transcribed off this thread, with any spoken marks; the
        // input comes back here once it is, for the agent it was meant for.
        // Saved, it goes at once, and is transcribed while it waits.
        if !saved && hearing::has_unheard(update) {
            return done(self.start_spoken(
                update,
                &key,
                root && initial.is_none(),
                &current,
                initial,
            ));
        }
        Ok(Some(current))
    }
}
