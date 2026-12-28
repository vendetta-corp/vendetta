//! An agent that a chat's `/stop` or `/delete` signaled and that takes its
//! time to exit: what is sent there meanwhile waits, and once that exact
//! process is gone, the stop or the deletion finishes and what waited goes.

use super::*;

/// How many messages, as a sentence's subject.
fn messages(count: usize) -> String {
    match count {
        1 => "The message you sent meanwhile goes".to_owned(),
        count => format!("The {count} messages you sent meanwhile go"),
    }
}

impl Router {
    /// Whether a message may wait for the exit of topic `index`'s agent, as
    /// only an `ordinary` prompt to a known conversation restores it; else why
    /// not. `queued`: sent with `/queue`.
    pub(super) fn restores(
        &self,
        index: usize,
        ordinary: bool,
        queued: bool,
    ) -> std::result::Result<(), &'static str> {
        if queued {
            Err(
                "/queue needs a running agent, so nothing was sent. Without /queue, your message waits for the exit.",
            )
        } else if !ordinary {
            Err("Nothing was done; try again once it has exited.")
        } else if !self.state.topics[index].session_known {
            Err(
                "Its conversation was never identified, so a message cannot restore it. Nothing was sent.",
            )
        } else {
            Ok(())
        }
    }

    /// Owner input to a chat whose agent was told to exit: a message that
    /// `restores` the conversation waits for the exit, unless the chat is
    /// then deleted. Anything else is refused, with `why`.
    pub(super) fn input_while_exiting(
        &mut self,
        update: &Incoming,
        index: usize,
        restores: std::result::Result<(), &str>,
    ) -> Result<()> {
        let topic = &self.state.topics[index];
        let Some(Pending::Terminate {
            sequence, delete, ..
        }) = topic.pending
        else {
            anyhow::bail!("No stop is under way");
        };
        let (key, process) = (topic.conversation_key.clone(), topic.process_key.clone());
        if delete {
            return self.rejected_input(update, Refusal::Deleting, "This chat's agent is still stopping, and the chat is deleted once it has exited. Nothing was sent.");
        }
        if update.sequence < sequence {
            return self.rejected_input(
                update,
                Refusal::Stopping,
                "This was sent before the agent was stopped. It was dropped.",
            );
        }
        if let Err(why) = restores {
            return self.rejected_input(
                update,
                Refusal::Stopping,
                &format!("The agent is still stopping. {why}"),
            );
        }
        self.hold_for_exit(update, &key, &process)
    }

    /// Finishes each stop and deletion whose exact process has exited since.
    /// One gone from the listing without proof of its exit keeps its chat
    /// waiting until the fence's timeout.
    pub(super) fn settle_exits(&mut self, agents: &[Agent]) -> Result<()> {
        let mut result = Ok(());
        for index in 0..self.state.topics.len() {
            let topic = &self.state.topics[index];
            let Some(Pending::Terminate {
                sequence,
                delete,
                kept,
            }) = topic.pending
            else {
                continue;
            };
            let listed = agents
                .iter()
                .any(|agent| agent.process_key == topic.process_key);
            if listed || topic.deleted || self.unnamed(index) {
                continue;
            }
            let recorded_run = match self.exited(index) {
                Ok(Some(runs)) => runs,
                Ok(None) => continue,
                Err(error) => {
                    result = result.and(Err(error));
                    continue;
                }
            };
            self.active()?;
            let key = self.state.topics[index].conversation_key.clone();
            // The stop held back the deletion asked for elsewhere: look again.
            if self.deletion_asked(index) {
                self.deletions_settled(false);
            }
            // Resumed elsewhere meanwhile: nothing here may touch the new run.
            let running = agents.iter().find(|agent| agent.conversation_key == key);
            if delete {
                let runs = recorded_run || running.is_some();
                result = result.and(self.finish_deletion(index, sequence, runs, !kept));
                continue;
            }
            // Only a listed run can take what waited: the next look may list it.
            if recorded_run && running.is_none() {
                continue;
            }
            self.state.topics[index].pending = None;
            self.save()?;
            result = result.and(self.finish_stop(index, sequence, running));
        }
        result
    }

    /// Whether the topic's exact process is known to have exited: the history
    /// says so, or, holding nothing of it, the worker finds it gone. If so,
    /// whether the history has another process running its conversation.
    fn exited(&mut self, index: usize) -> Result<Option<bool>> {
        let topic = &self.state.topics[index];
        let (key, process) = (topic.conversation_key.clone(), topic.process_key.clone());
        let history = self.call("list_history", json!({"conversation_key": key}))?;
        let entries = history["entries"]
            .as_array()
            .context("History is unavailable")?;
        let recorded = entries.iter().find(|entry| {
            entry["conversation_key"] == key.as_str() && entry["process_key"] == process.as_str()
        });
        let exited = match recorded {
            Some(entry) => entry["exited"] == true,
            None => self.control.process_gone(&process).gone,
        };
        Ok(exited.then(|| reset::runs_again(entries, &key, &process)))
    }

    fn finish_stop(&mut self, index: usize, sequence: i64, running: Option<&Agent>) -> Result<()> {
        let runs = running.is_some();
        let topic = &self.state.topics[index];
        let key = topic.conversation_key.clone();
        let destination = topic
            .destination
            .clone()
            .context("Agent topic is unbound")?;
        let dropped = self.drop_held_before(&key, sequence)?;
        let archived = if runs { Ok(true) } else { self.archive(index) };
        // The chat takes no input while its last answer may or may not have come.
        let unsettled = matches!(
            self.state.topics[index].pending,
            Some(Pending::Reply { .. })
        );
        let waiting = match self.held_prompts.get_mut(&key) {
            Some(held) => {
                held.behind_last_answer = unsettled;
                held.len()
            }
            None => 0,
        };
        let then = match (runs, waiting) {
            (false, 0) => self.preserved(index).to_owned(),
            (false, count) if unsettled => format!(
                "Its last answer may not have arrived. {} to its restored conversation once that is settled, within 15 minutes.",
                messages(count)
            ),
            (false, count) => format!("{} to its restored conversation now.", messages(count)),
            (true, 0) => "Its conversation already runs again.".to_owned(),
            (true, count) => format!(
                "Its conversation already runs again. {} there now.",
                messages(count)
            ),
        };
        let dropped = dropped.map_or(String::new(), |dropped| format!(" {dropped}"));
        let said = self.notice(
            &destination,
            &format!("Agent exit confirmed.{dropped} {then}"),
        );
        if let Some(agent) = running {
            self.follow(index, agent)?;
        }
        if !unsettled {
            self.send_held(index, None)?;
        }
        archived.map(|_| ()).and(said)
    }

    /// What a stopped agent's chat keeps, for that chat, once it was archived
    /// as far as it could be.
    pub(super) fn preserved(&self, index: usize) -> &'static str {
        let topic = &self.state.topics[index];
        if topic.session_known && matches!(topic.pending, Some(Pending::Reply { .. })) {
            "The conversation and topic are preserved. Its last answer may not have arrived: once that is settled, within 15 minutes, a new prompt here restores the conversation."
        } else if topic.session_known {
            "The conversation and topic are preserved; send a new prompt here to restore it."
        } else {
            "The topic is preserved. Its conversation was never identified, so a prompt here cannot restore it."
        }
    }

    /// The deletion stays recorded until it is handed over: what fails before
    /// that is tried again at the next look, and what fails after is said.
    fn finish_deletion(
        &mut self,
        index: usize,
        sequence: i64,
        runs: bool,
        unless_kept: bool,
    ) -> Result<()> {
        // Deleted from elsewhere meanwhile: that request takes the topic.
        if self.deletion_asked(index) {
            self.state.topics[index].pending = None;
            return self.save();
        }
        let done = if runs {
            self.kept_running(index)
        } else {
            self.delete_exited(index, sequence, unless_kept)
        };
        let topic = &self.state.topics[index];
        let handed_over = !matches!(topic.pending, Some(Pending::Terminate { .. }));
        let retry = if topic.pending.is_none() {
            " If they are still here, send /delete again."
        } else {
            ""
        };
        let destination = topic
            .destination
            .clone()
            .context("Agent topic is unbound")?;
        let told = topic.deleted || runs;
        if handed_over {
            self.active()?;
            if done.is_err() && !told {
                let _ = self.notice(&destination, &format!("The agent exited, but it could not be confirmed that this chat and its conversation were deleted. It is not tried again.{retry}"));
            }
            self.state.update = None;
            self.save()?;
        }
        done
    }

    /// Sends what waited for the topic's agent to exit, in order, each as if
    /// it came now: the first restores the conversation. `saves`: the agent that
    /// runs and whose worker saves them, up to the first it does not save.
    pub(super) fn send_held(&mut self, index: usize, saves: Option<&Agent>) -> Result<()> {
        let key = self.state.topics[index].conversation_key.clone();
        let Some(mut held) = self.held_prompts.remove(&key) else {
            return Ok(());
        };
        if saves.is_some() {
            (held.after_exit, held.not_yet) = (false, false);
        }
        while let Some(mut update) = held.updates.pop_front() {
            if let Some(agent) = saves {
                if !self.saved_from_here(&update, agent) {
                    held.updates.push_front(update);
                    self.held_prompts.insert(key, held);
                    break;
                }
                self.retry(&key, &update);
            }
            self.release_held_input(&key, update.sequence);
            if let Some((_, process)) = &mut update.album_target {
                process.clone_from(&self.state.topics[index].process_key);
            }
            self.waited = Some((key.clone(), std::mem::take(&mut held.wait)));
            let sent = self.dispatch_collected_input(&update);
            self.waited = None;
            self.settle_held(&key, &update);
            sent?;
            // It waits again, as for the restored terminal: so does the rest.
            if self.held_prompts.contains_key(&key) {
                for update in held.updates {
                    self.release_held_input(&key, update.sequence);
                    self.hold_followup_prompt(&update, &key)?;
                }
                break;
            }
        }
        Ok(())
    }
}
