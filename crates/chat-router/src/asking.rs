//! What an agent asks: todos, structured questions and their menus, and approvals with their buttons.

use super::*;
use crate::app_wire::{Answerable, UnanswerableReason as Why, unanswerable_notice};

/// A worker's refusal `reason` as a card shows it; `None` when the card can
/// still be answered: the answer itself was refused, the refusal may pass
/// (a dialog not on screen yet), or it gave no reason.
fn refused_as(reason: &Value) -> Option<Answerable> {
    match reason.as_str()? {
        "exited" => Some(Answerable::message(Why::Exited)),
        "closed" => Some(Answerable::no_longer(Why::Closed)),
        "unreachable" | "unavailable" | "terminal_only" | "no_tmux" => {
            Some(Answerable::no_longer(Why::Unreachable))
        }
        _ => None,
    }
}

impl Router {
    /// Why the process that asked can no longer take an answer from here:
    /// it exited, or another process took its conversation over.
    pub(super) fn gone_as(&mut self, key: &str, process_key: &str) -> Answerable {
        match self.target(key, false) {
            Ok(agent) if agent.process_key != process_key => Answerable::no_longer(Why::Restarted),
            Ok(_) => Answerable::no_longer(Why::Closed),
            Err(_) => Answerable::message(Why::Exited),
        }
    }

    /// The topic's open question menus and approval lose their buttons, each
    /// saying how it can still be answered: the agent exited or restarted.
    pub(super) fn retire_asks(&mut self, index: usize, answerable: Answerable) -> Result<()> {
        let Some(destination) = self.state.topics[index].destination.clone() else {
            return Ok(());
        };
        let menus = std::mem::take(&mut self.state.topics[index].question_menus);
        let approval = self.state.topics[index].approval.take();
        if menus.is_empty() && approval.is_none() {
            return Ok(());
        }
        // Forgotten before the cleanup, which is never retried.
        self.save()?;
        for id in menus {
            let _ = self
                .effect()?
                .clear_unanswerable(&destination, &id, answerable.clone());
        }
        if let Some(menu) = approval {
            let _ = self.effect()?.settle_approval(
                &destination,
                &menu.message,
                crate::app_wire::ApprovalDecision::Closed,
                Some(answerable),
            );
        }
        Ok(())
    }

    pub(super) fn read_todos(&mut self, agent: &Agent) -> Result<Todos> {
        let value = self.call("read_agent_todos", json!({"id":agent.id}))?;
        ensure!(
            serde_json::to_vec(&value)?.len() <= 64 * 1024,
            "Native todo payload too large"
        );
        let snapshot: Todos =
            serde_json::from_value(value).context("Invalid native todo inspection")?;
        ensure!(snapshot.id == agent.id, "Native todo target changed");
        if let Some(plan) = &snapshot.todos {
            ensure!(
                plan.phases.iter().map(|p| p.items.len()).sum::<usize>() <= 256,
                "Native todo task limit exceeded"
            );
        }
        // The worker read the exact process the handle names and checked it
        // again after; the current listing confirms the binding without
        // another scan.
        let agents = self.discover_observed()?;
        let fresh = self.target_in(&agents, &agent.conversation_key, false)?;
        ensure!(
            fresh.id == agent.id
                && fresh.process_key == agent.process_key
                && fresh.session_id == agent.session_id,
            "Native todo target changed"
        );
        Ok(snapshot)
    }

    pub(super) fn question_state(&mut self, agent: &Agent) -> Result<QuestionState> {
        // A harness with no native questions: only a dialog its screen shows,
        // once its terminal held a message.
        if !self.has(agent.provider.as_str(), Capability::NativeInteraction)
            && self.screen_held.contains(&agent.conversation_key)
        {
            let question = self.dialog_question(agent)?;
            return Ok(QuestionState {
                id: agent.id.clone(),
                question,
                images_supported: false,
            });
        }
        if !self.has(agent.provider.as_str(), Capability::NativeInteraction)
            || !matches!(
                agent.state,
                AgentState::Idle | AgentState::Input | AgentState::Running
            )
        {
            return Ok(QuestionState {
                id: agent.id.clone(),
                question: None,
                images_supported: false,
            });
        }
        let mut state: QuestionState =
            serde_json::from_value(self.call("read_agent_question", json!({"id":agent.id}))?)
                .map_err(|_| anyhow::anyhow!("Invalid native question inspection"))?;
        ensure!(state.id == agent.id, "Native question target changed");
        if let Some(question) = &state.question {
            question.validate()?;
            self.dialogs.remove(&agent.conversation_key);
        } else {
            state.question = self.dialog_question(agent)?;
        }
        Ok(state)
    }

    /// A dialog the agent's terminal shows that its bridge did not raise
    /// (its harness's own confirmation, an MCP server's form, a panel or
    /// dialog someone opened there), as the question the owner answers here,
    /// in every chat: only one its terminal takes an answer to, and none the
    /// owner chose to leave open.
    fn dialog_question(&mut self, agent: &Agent) -> Result<Option<vendetta_protocol::Question>> {
        let key = &agent.conversation_key;
        let screen = self.screen_held.contains(key);
        if (agent.state != AgentState::Input && !screen) || agent.question_pending {
            self.dialogs.remove(key);
            return Ok(None);
        }
        let read = self.call(
            "read_agent_dialog",
            json!({"id": agent.id, "screen": screen}),
        )?;
        ensure!(read["id"] == agent.id, "Dialog target changed");
        if read["dialog"].is_null() {
            self.screen_held.remove(key);
        }
        let Some(dialog) =
            serde_json::from_value::<Option<vendetta_protocol::Dialog>>(read["dialog"].clone())
                .ok()
                .flatten()
                .filter(|dialog| dialog.validate().is_ok() && dialog.answer.is_some())
                .filter(|dialog| {
                    self.left_dialogs.get(key) != Some(&dialog.id) && !dialog.is_panel()
                })
        else {
            self.dialogs.remove(key);
            return Ok(None);
        };
        let (header, question) = match (&dialog.header, &dialog.question) {
            (header, Some(question)) => (header.clone(), question.clone()),
            (Some(header), None) => (None, header.clone()),
            (None, None) => (None, "Answer the dialog in its terminal.".to_owned()),
        };
        let question = vendetta_protocol::Question {
            id: dialog.id.clone(),
            questions: vec![vendetta_protocol::QuestionItem {
                id: "dialog".into(),
                question,
                header,
                options: dialog
                    .options
                    .iter()
                    .map(|option| vendetta_protocol::QuestionOption {
                        label: option.label.clone(),
                        description: option.description.clone(),
                        preview: None,
                    })
                    .collect(),
                multi: false,
                recommended: None,
                custom: dialog.takes_text(),
            }],
        };
        question.validate()?;
        self.dialogs.insert(key.clone(), dialog);
        Ok(Some(question))
    }

    pub(super) fn clear_question_menus(&mut self, index: usize) -> Result<bool> {
        if self.state.topics[index].question_menus.is_empty() {
            return Ok(true);
        }
        let destination = self.state.topics[index]
            .destination
            .clone()
            .context("Question menu destination is unbound")?;
        // Forget receipts before editing: an uncertain cleanup must never replay
        // an answer or interfere with subsequent question/final delivery.
        let menus = std::mem::take(&mut self.state.topics[index].question_menus);
        self.save()?;
        let mut cleared = true;
        for id in menus {
            self.active()?;
            cleared &= self.effect()?.clear_keyboard(&destination, &id).is_ok();
        }
        Ok(cleared)
    }

    /// Posts the question's current page as its one live menu: menus shown
    /// for it before lose their buttons first.
    pub(super) fn show_question(&mut self, key: &str, destination: &Destination) -> Result<()> {
        ensure!(
            self.questions.contains_key(key),
            "Question is no longer active"
        );
        if let Some(index) = self.state.topics.iter().position(|topic| {
            topic.conversation_key == key && topic.destination.as_ref() == Some(destination)
        }) {
            self.clear_question_menus(index)?;
        }
        let draft = self
            .questions
            .get(key)
            .context("Question is no longer active")?;
        let (text, markup) = draft.render()?;
        self.unannounced.remove(key);
        let card = if self.transport.capabilities().question_cards {
            Some(serde_json::to_value(draft.card()?)?)
        } else {
            None
        };
        let mut parts = self.transport.render(&text, Format::Question)?;
        let last = parts.last_mut().context("Question has no visible text")?;
        last.payload["reply_markup"] = markup;
        if let Some(card) = card {
            last.payload["question"] = card;
        }
        self.notice_parts(destination, &parts)
    }

    /// After input refused because a question is open, its card again, so
    /// the owner can answer from the chat; none when the bridge cannot reach it.
    pub(super) fn reshow_question(
        &mut self,
        index: usize,
        agent: &Agent,
        destination: &Destination,
    ) -> Result<()> {
        self.sync_question(index, agent, false)?;
        if self.questions.contains_key(&agent.conversation_key) {
            self.show_open_question(index, &agent.conversation_key, destination)?;
        }
        Ok(())
    }

    /// The question's menu again below a refusal; a client that draws cards
    /// already shows its live card, which stays the only one.
    fn show_open_question(
        &mut self,
        index: usize,
        key: &str,
        destination: &Destination,
    ) -> Result<()> {
        if self.transport.capabilities().question_cards
            && !self.state.topics[index].question_menus.is_empty()
        {
            return Ok(());
        }
        self.show_question(key, destination)
    }

    /// Whether `update` waits behind an open question: a plain message, in
    /// any chat; a reply to the card is its answer.
    pub(super) fn holds_behind_question(&self, update: &Incoming) -> bool {
        update.callback.is_none()
            && update.reply_to.is_none()
            && update.voice.is_none()
            && update.reply_voice.is_none()
    }

    /// The agent's terminal held the owner's message: a dialog its bridge has
    /// just found. Its card, a left one's again; the message waits behind it
    /// unless it is a press or reply, which is refused. False when no card
    /// can show, for the plain refusal.
    pub(super) fn held_by_dialog(
        &mut self,
        index: usize,
        agent: &Agent,
        update: &Incoming,
    ) -> Result<bool> {
        let key = agent.conversation_key.clone();
        self.left_dialogs.remove(&key);
        self.screen_held.insert(key.clone());
        // The agent as its bridge reads it now, waiting on the dialog.
        let Some(agent) = self
            .discover()?
            .into_iter()
            .find(|fresh| fresh.conversation_key == key && fresh.process_key == agent.process_key)
        else {
            return Ok(false);
        };
        let agent = &agent;
        if !self.sync_question(index, agent, false)? || !self.questions.contains_key(&key) {
            return Ok(false);
        }
        if self.holds_behind_question(update) {
            self.hold_behind_question(update, agent)?;
        } else {
            self.refuse_input(update, Refusal::QuestionOpen)?;
        }
        self.show_question(&key, &update.destination)?;
        Ok(true)
    }

    /// Holds owner input sent while the agent waits on a question, shown
    /// waiting, until the question ends; `retry_held_prompts` sends it then,
    /// through every normal guard. Held only in memory, like a resume's.
    /// A chat that marks no message waiting (Telegram, Discord) says so.
    pub(super) fn hold_behind_question(&mut self, update: &Incoming, agent: &Agent) -> Result<()> {
        let key = agent.conversation_key.clone();
        let before = self.held_prompts.get(&key).map_or(0, |held| held.len());
        self.hold_question_input(update, &key, &agent.process_key)?;
        if self.held_prompts.get(&key).map_or(0, |held| held.len()) == before {
            return Ok(()); // Refused: the queue is full.
        }
        let mut marked = false;
        if let Some(message) = update.message_id.as_deref() {
            marked = self
                .effect()?
                .input_delivery(
                    &update.destination,
                    message,
                    Some(crate::app_wire::Receipt::Waiting),
                )
                .unwrap_or(false);
            let _ = self
                .effect()?
                .input_cancellable(&update.destination, message);
        }
        if !marked {
            self.notice(
                &update.destination,
                "Held: it goes to the agent once the question above is answered.",
            )?;
        }
        Ok(())
    }

    /// Shows a question's current page in the menu that was pressed, when it
    /// fits one message. False when it did not, for a new menu instead.
    pub(super) fn turn_question_page(
        &mut self,
        key: &str,
        destination: &Destination,
        menu: &str,
    ) -> bool {
        let Some(draft) = self.questions.get(key) else {
            return false;
        };
        let Ok((text, markup)) = draft.render() else {
            return false;
        };
        let Ok(card) = draft.card() else {
            return false;
        };
        let Ok(mut parts) = self.transport.render(&text, Format::Question) else {
            return false;
        };
        let [part] = parts.as_mut_slice() else {
            return false;
        };
        part.payload["reply_markup"] = markup;
        let Ok(card) = serde_json::to_value(card) else {
            return false;
        };
        part.payload["question"] = card;
        self.commit_or_skip()
            && self
                .transport
                .unrecorded()
                .edit(destination, menu, part)
                .is_ok()
    }

    pub(crate) fn sync_question(
        &mut self,
        index: usize,
        agent: &Agent,
        announce: bool,
    ) -> Result<bool> {
        let state = self.question_state(agent)?;
        let key = &agent.conversation_key;
        let pending = state.question.is_some()
            || (agent.question_pending
                && matches!(agent.state, AgentState::Idle | AgentState::Input));
        let id = state.question.as_ref().map(|question| question.id.clone());
        // The native question this topic showed has just ended, here or in
        // the terminal: a provider's status record that still says one is
        // open lags the bridge, and is no question the bridge cannot reach.
        if id.is_some() || !agent.question_pending {
            self.answered.remove(key);
        }
        let resolved = id.is_none()
            && (self.state.topics[index].question_id.is_some() || self.answered.contains(key));
        let changed = self.state.topics[index].question_id != id;
        let pending_changed = self.state.topics[index].question_pending != pending;
        if changed {
            self.clear_question_menus(index)?;
        }
        if let Some(question) = state.question {
            if self
                .questions
                .get(key)
                .is_none_or(|draft| draft.nonce() != question.id)
            {
                let dialog = self.dialogs.contains_key(key);
                let harness = self.harnesses().get(agent.provider.as_str());
                let draft = if dialog {
                    Draft::dialog(question, harness)?
                } else {
                    Draft::new(question, harness)?
                };
                self.questions.insert(key.clone(), draft);
            }
        } else {
            self.questions.remove(key);
        }
        if changed || pending_changed {
            self.state.topics[index].question_id = id;
            self.state.topics[index].question_pending = pending;
            self.save()?;
        }
        if !pending || resolved {
            self.unannounced.remove(key);
        } else if (changed || pending_changed) && !announce {
            // Seen first by owner input or a control: the chat's own sync
            // still shows it.
            self.unannounced.insert(key.clone());
        }
        let announce = announce
            && pending
            && !resolved
            && (changed || pending_changed || self.unannounced.remove(key));
        if announce {
            let destination = self.state.topics[index]
                .destination
                .clone()
                .context("Unbound question topic")?;
            if self.questions.contains_key(key) {
                self.show_question(key, &destination)?;
            } else {
                self.status_notice(&destination, "Agent has a structured question. This provider/session has no active native question bridge; answer in its terminal. Ordinary messages and photos will not be typed into the dialog.")?;
            }
        }
        Ok(pending)
    }

    pub(super) fn request_reply(
        &mut self,
        destination: &Destination,
        text: &str,
    ) -> Result<String> {
        // Send the complete projection first, retaining the native force-reply prompt
        // as the final message so replies still bind to the exact question.
        if self.personal_destination(destination) {
            self.notice_parts(destination, &[])?;
        }
        ensure!(
            !self.notice_pending(destination),
            "A question prompt delivery is uncertain"
        );
        self.state.notices.push(NoticeIntent {
            destination: destination.clone(),
            chunk: 0,
        });
        self.save()?;
        self.active()?;
        let id = self
            .effect()?
            .request_reply(destination, text)
            .map_err(|_| anyhow::anyhow!("Question reply prompt outcome is uncertain"))?;
        ensure!(bounded(&id, 128), "Invalid question reply prompt receipt");
        self.state.notices.pop();
        self.save()?;
        Ok(id)
    }

    /// Shows Allow/Deny for the agent's open permission dialog where the owner
    /// can answer it, and takes them away once it closes. True while shown.
    pub(super) fn sync_approval(&mut self, index: usize, agent: &Agent) -> Result<bool> {
        if !self.transport.capabilities().approval_buttons {
            return Ok(false);
        }
        let open = if agent.state == AgentState::Approval {
            let read = self.call("read_agent_approval", json!({"id": agent.id}))?;
            ensure!(read["id"] == agent.id, "Approval target changed");
            serde_json::from_value::<Option<OpenApproval>>(read["approval"].clone())
                .ok()
                .flatten()
        } else {
            None
        };
        let current = self.state.topics[index].approval.clone();
        if let (Some(menu), Some(open)) = (&current, &open)
            && menu.id == open.id
            && menu.process_key == agent.process_key
        {
            return Ok(true);
        }
        let destination = self.state.topics[index]
            .destination
            .clone()
            .context("Unbound approval topic")?;
        if let Some(menu) = current {
            // Forgotten before the cleanup, which is never retried.
            self.state.topics[index].approval = None;
            self.save()?;
            let why = if menu.process_key == agent.process_key {
                Why::Closed
            } else {
                Why::Restarted
            };
            let _ = self.effect()?.settle_approval(
                &destination,
                &menu.message,
                crate::app_wire::ApprovalDecision::Closed,
                Some(Answerable::no_longer(why)),
            );
        }
        let Some(open) = open else {
            return Ok(false);
        };
        ensure!(
            !self.notice_pending(&destination),
            "An earlier notice for this destination has an uncertain outcome; it will not be replayed"
        );
        let token: String = crate::random_bytes::<16>()?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let mut parts = self.transport.render(&open.text(), Format::Plain)?;
        let last = parts.last_mut().context("Approval has no visible text")?;
        last.payload["approval"] = serde_json::to_value(open.card())?;
        last.payload["reply_markup"] = json!({"inline_keyboard": [[
            {"text": "Allow once", "callback_data": format!("a:{token}:allow")},
            {"text": "Deny", "callback_data": format!("a:{token}:deny")},
        ]]});
        let count = parts.len();
        for (chunk, part) in parts.iter().enumerate() {
            self.active()?;
            self.state.notices.push(NoticeIntent {
                destination: destination.clone(),
                chunk,
            });
            self.save()?;
            self.active()?;
            if chunk + 1 == count {
                let message = self
                    .approval_send(agent, |router| {
                        router.delivery()?.send_tracked(&destination, part)
                    })
                    .map_err(|_| anyhow::anyhow!("Approval send outcome is uncertain"))?;
                ensure!(bounded(&message, 256), "Invalid approval receipt");
                self.state.topics[index].approval = Some(ApprovalMenu {
                    id: open.id.clone(),
                    process_key: agent.process_key.clone(),
                    message,
                    token: token.clone(),
                });
            } else {
                self.approval_send(agent, |router| router.delivery()?.send(&destination, part))
                    .map_err(|_| {
                        anyhow::anyhow!(
                            "Messaging notice outcome is uncertain; it will not be replayed"
                        )
                    })?;
            }
            self.state.notices.pop();
            self.save()?;
        }
        Ok(true)
    }

    /// Tells the chat, once, of a dialog the agent waits on in its terminal
    /// that no one can answer from here (its harness's own confirmations, an
    /// MCP server's request): what it asks and its choices. Recorded before
    /// it is sent, so it is never told twice.
    pub(super) fn sync_dialog(&mut self, index: usize, agent: &Agent) -> Result<()> {
        let open = if agent.state == AgentState::Input && !agent.question_pending {
            let read = self.call("read_agent_dialog", json!({"id": agent.id}))?;
            ensure!(read["id"] == agent.id, "Dialog target changed");
            serde_json::from_value::<Option<vendetta_protocol::Dialog>>(read["dialog"].clone())
                .ok()
                .flatten()
                .filter(|dialog| dialog.validate().is_ok())
        } else {
            None
        };
        let key = agent.conversation_key.clone();
        let Some(open) = open else {
            self.young_dialogs.remove(&key);
            if self.state.topics[index].dialog.take().is_some() {
                self.save()?;
            }
            return Ok(());
        };
        // One the owner answers here is its question card instead; one they
        // left open is told of by their next message.
        if open.answer.is_some() {
            self.young_dialogs.remove(&key);
            return Ok(());
        }
        // In a tmux pane it may not be drawn yet (an MCP form is told before
        // Claude draws it): looked at again each tick, and told only if no
        // card can show it by then.
        if !agent.pane.is_empty() {
            let seen = match self.young_dialogs.get(&key) {
                Some((id, seen)) if *id == open.id => *seen,
                _ => {
                    let now = std::time::Instant::now();
                    self.young_dialogs
                        .insert(key.clone(), (open.id.clone(), now));
                    now
                }
            };
            if seen.elapsed() < self.dialog_drawn_wait {
                return Ok(());
            }
        }
        self.young_dialogs.remove(&key);
        let notice = DialogNotice {
            id: open.id.clone(),
            process_key: agent.process_key.clone(),
        };
        if self.state.topics[index].dialog.as_ref() == Some(&notice) {
            return Ok(());
        }
        let destination = self.state.topics[index]
            .destination
            .clone()
            .context("Unbound dialog topic")?;
        self.state.topics[index].dialog = Some(notice);
        self.save()?;
        let name = self.harnesses().name(agent.provider.as_str());
        self.notice(&destination, &open.text(&name))
    }

    /// The owner's Allow or Deny for the exact dialog its buttons were shown
    /// for, once: the menu is forgotten before the answer goes out.
    pub(super) fn approval_callback(&mut self, update: &Incoming) -> Result<()> {
        let callback = update.callback.as_ref().context("Missing approval press")?;
        let fields: Vec<&str> = callback.data.split(':').collect();
        let allow = match fields.as_slice() {
            ["a", _, "allow"] => true,
            ["a", _, "deny"] => false,
            _ => {
                self.callback_refusal(update, "Unknown approval control. Nothing was sent.");
                return Ok(());
            }
        };
        let token = fields[1];
        let Some(index) = self.state.topics.iter().position(|topic| {
            topic.destination.as_ref() == Some(&update.destination)
                && topic
                    .approval
                    .as_ref()
                    .is_some_and(|menu| menu.token == token)
        }) else {
            // Settled already, perhaps by an edit whose outcome is unknown,
            // which is never replayed.
            self.callback_refusal(update, "This approval is no longer open. Nothing was sent.");
            return Ok(());
        };
        let menu = self.state.topics[index]
            .approval
            .clone()
            .context("Approval menu vanished")?;
        let key = self.state.topics[index].conversation_key.clone();
        let current = self.target(&key, false).ok().filter(|agent| {
            agent.process_key == menu.process_key && agent.state == AgentState::Approval
        });
        self.state.topics[index].approval = None;
        self.save()?;
        use crate::app_wire::ApprovalDecision;
        let Some(agent) = current else {
            let answerable = self.gone_as(&key, &menu.process_key);
            let _ = self.effect()?.settle_approval(
                &update.destination,
                &menu.message,
                ApprovalDecision::Closed,
                Some(answerable.clone()),
            );
            self.callback_refusal(update, unanswerable_notice(&answerable));
            return Ok(());
        };
        let answer = self.call(
            "answer_agent_approval",
            json!({"id": agent.id, "approval_id": menu.id, "allow": allow}),
        );
        // The card says how it ended, in place of its buttons, and when it
        // was refused, why it can no longer be answered.
        let (decision, answerable) = match &answer {
            Ok(receipt) if receipt["answered"] == true && allow => {
                (ApprovalDecision::Allowed, None)
            }
            Ok(receipt) if receipt["answered"] == true => (ApprovalDecision::Denied, None),
            Ok(receipt) => (
                ApprovalDecision::Closed,
                Some(
                    refused_as(&receipt["reason"])
                        .unwrap_or_else(|| Answerable::no_longer(Why::Closed)),
                ),
            ),
            Err(_) => (ApprovalDecision::Closed, None),
        };
        let _ = self.effect()?.settle_approval(
            &update.destination,
            &menu.message,
            decision,
            answerable.clone(),
        );
        match answer {
            Ok(receipt) if receipt["answered"] == true => {
                self.answered_approvals.insert(agent.process_key.clone());
                self.callback_notice(update, if allow { "Allowed" } else { "Denied" });
            }
            Ok(_) => {
                let answerable = answerable.unwrap_or_else(|| Answerable::no_longer(Why::Closed));
                self.callback_refusal(update, unanswerable_notice(&answerable));
            }
            Err(_) => self.callback_refusal(
                update,
                "The answer's outcome is unknown; check the agent before answering again.",
            ),
        }
        Ok(())
    }

    pub(super) fn callback_notice(&mut self, update: &Incoming, text: &str) {
        if let Some(callback) = &update.callback
            && self.commit_or_skip()
        {
            let _ = self
                .transport
                .unrecorded()
                .answer_callback(&callback.id, text);
        }
    }

    /// A press that did nothing, or whose outcome is unknown, says so as a
    /// warning where the platform shows one.
    pub(super) fn callback_refusal(&mut self, update: &Incoming, text: &str) {
        if let Some(callback) = &update.callback
            && self.commit_or_skip()
        {
            let _ = self
                .transport
                .unrecorded()
                .answer_callback_refusal(&callback.id, text);
        }
    }

    pub(super) fn question_update(
        &mut self,
        index: usize,
        agent: &Agent,
        update: &Incoming,
    ) -> Result<bool> {
        let pending = self.sync_question(index, agent, false);
        let pending = self.input_preflight(update, pending)?;
        let key = &agent.conversation_key;
        if self.holds_behind_question(update) && pending {
            self.hold_behind_question(update, agent)?;
            return Ok(true);
        }
        // A reply to this question's live menu is its custom answer.
        let to_menu = update
            .reply_to
            .as_ref()
            .is_some_and(|id| self.state.topics[index].question_menus.contains(id));
        let Some(draft) = self.questions.get_mut(key) else {
            if update.callback.is_some() {
                // Its menu's cleanup, perhaps uncertain, is never replayed.
                self.callback_refusal(update, "This question is no longer active.");
                return Ok(true);
            }
            if update.reply_to.is_some() {
                self.rejected_input(update, Refusal::StaleQuestionReply, "This question reply is stale. It was not sent as a new prompt; use the current question's buttons.")?;
                return Ok(true);
            }
            if pending {
                self.rejected_input(update, Refusal::NoQuestionBridge, "Answer this structured question in the provider terminal. A native question bridge is not available; nothing was sent.")?;
            }
            return Ok(pending);
        };
        if update.photo.is_some()
            || update.voice.is_some()
            || update.reply_voice.is_some()
            || update.reply_photo.is_some()
            || update.document.is_some()
            || update.reply_document.is_some()
        {
            self.rejected_input(update, Refusal::QuestionOpen, "Attachments are not structured question answers. Answer or cancel this question first, then send the attachment.")?;
            self.show_open_question(index, key, &update.destination)?;
            return Ok(true);
        }
        let nonce = draft.nonce().to_owned();
        let action = if let Some(callback) = &update.callback {
            draft.callback(&callback.data)
        } else if update.reply_to.is_some() {
            draft.text(
                update.reply_to.as_deref(),
                update.text.as_deref().unwrap_or_default(),
                to_menu,
            )
        } else {
            self.refuse_input(update, Refusal::QuestionOpen)?;
            self.show_open_question(index, key, &update.destination)?;
            return Ok(true);
        };
        let action = match action {
            Ok(action) => action,
            Err(_) => {
                self.refuse_input(update, Refusal::InvalidAnswer)?;
                self.callback_refusal(
                    update,
                    "Question view changed. Use the latest question buttons.",
                );
                self.show_open_question(index, key, &update.destination)?;
                if update.callback.is_none() {
                    self.notice(&update.destination, "That text does not match the current reply prompt. Choose Other or Note again; nothing was submitted.")?;
                }
                return Ok(true);
            }
        };
        if let Some(callback) = &update.callback
            && !self.state.topics[index]
                .question_menus
                .contains(&callback.message_id)
        {
            ensure!(
                bounded(&callback.message_id, 256)
                    && self.state.topics[index].question_menus.len() < MAX_QUESTION_MENUS,
                "Invalid question menu receipt"
            );
            // A verified click also supplies the receipt for a menu already on
            // screen before this worker began tracking question messages.
            self.state.topics[index]
                .question_menus
                .push(callback.message_id.clone());
            self.save()?;
        }
        match action {
            Action::Selected(text) => self.callback_notice(update, &text),
            Action::Render => {
                self.callback_notice(update, "Question updated.");
                // A card turns its page in place, so one menu stays live:
                // the one pressed, or the one a note replied to.
                let menu = match &update.callback {
                    Some(callback) => Some(callback.message_id.clone()),
                    None => update.reply_to.clone().filter(|_| to_menu),
                };
                let turned = match menu {
                    Some(menu) if self.transport.capabilities().question_cards => {
                        self.turn_question_page(key, &update.destination, &menu)
                    }
                    _ => false,
                };
                if !turned {
                    self.show_question(key, &update.destination)?;
                }
            }
            Action::AwaitText(text) => {
                let menu = update
                    .callback
                    .as_ref()
                    .context("Question text requires a selected menu")?
                    .message_id
                    .clone();
                // A card's client replies to the card from its composer.
                let id = if self.transport.capabilities().question_cards {
                    self.callback_notice(update, "Type your answer below.");
                    menu.clone()
                } else {
                    self.callback_notice(update, "Reply to the new question prompt.");
                    self.request_reply(&update.destination, &text)?
                };
                self.questions
                    .get_mut(key)
                    .context("Question changed")?
                    .set_reply_target(id, menu);
            }
            Action::Submit(_) | Action::Cancel => {
                let (answers, cancel) = match action {
                    Action::Submit(answers) => (answers, false),
                    Action::Cancel => (Vec::new(), true),
                    _ => unreachable!(),
                };
                self.state.topics[index].pending = Some(Pending::Input {
                    sequence: update.sequence,
                });
                self.save()?;
                delivery_event(DeliveryEvent::Dispatching, update, None);
                if let Some(dialog) = self.dialogs.get(key).filter(|dialog| dialog.id == nonce) {
                    let dialog = dialog.clone();
                    return self.answer_dialog(index, agent, update, &dialog, &answers);
                }
                let receipt = self.call(
                    "answer_agent_question",
                    json!({
                        "id":agent.id,"question_id":nonce,"answers":answers,"cancel":cancel,
                    }),
                )?;
                ensure!(
                    receipt["id"] == agent.id,
                    "Question answer receipt target changed"
                );
                if receipt["submitted"] != true {
                    ensure!(
                        receipt["rejected"] == true,
                        "Question answer outcome is uncertain"
                    );
                    self.state.topics[index].pending = None;
                    if receipt["submitted"] == false {
                        self.refuse_input(update, Refusal::AnswerRefused)?;
                    } else {
                        self.save()?;
                    }
                    match refused_as(&receipt["reason"]) {
                        Some(answerable) => {
                            self.retire_menu(index, update, answerable.clone());
                            self.callback_refusal(update, unanswerable_notice(&answerable));
                        }
                        None => self.callback_refusal(
                            update,
                            "That answer was refused. Nothing was submitted.",
                        ),
                    }
                    self.sync_question(index, agent, true)?;
                    return Ok(true);
                }
                self.question_answered(index, key, update, cancel)?;
            }
        }
        Ok(true)
    }

    /// The menu a refused answer came from loses its buttons, saying why; a
    /// reply to the menu retires the menu it replied to.
    fn retire_menu(&mut self, index: usize, update: &Incoming, answerable: Answerable) {
        let menu = match &update.callback {
            Some(callback) => Some(callback.message_id.clone()),
            None => update.reply_to.clone(),
        };
        let Some(menu) = menu else {
            return;
        };
        let menus = &mut self.state.topics[index].question_menus;
        let Some(at) = menus.iter().position(|id| *id == menu) else {
            return;
        };
        // Forgotten before the cleanup, which is never retried.
        menus.remove(at);
        if self.save().is_ok() && self.commit_or_skip() {
            let _ = self.transport.unrecorded().clear_unanswerable(
                &update.destination,
                &menu,
                answerable,
            );
        }
    }

    /// The agent took the owner's answer to its open question: its menus lose
    /// their buttons, and the chat shows what was answered.
    fn question_answered(
        &mut self,
        index: usize,
        key: &str,
        update: &Incoming,
        cancel: bool,
    ) -> Result<()> {
        let draft = self.questions.get(key);
        let answered = draft.map(|draft| draft.answered(cancel));
        let summary = if cancel {
            "Question cancelled.".to_owned()
        } else {
            draft
                .context("Accepted question draft is unavailable")?
                .submitted_summary()
        };
        self.state.topics[index].pending = None;
        self.state.topics[index].question_id = None;
        self.state.topics[index].question_pending = false;
        self.questions.remove(key);
        self.dialogs.remove(key);
        self.answered.insert(key.to_owned());
        self.accept_input(update)?;
        let cleared = self.clear_question_menus(index)?;
        self.callback_notice(
            update,
            if !cleared {
                "Answer accepted, but some menu buttons could not be cleared."
            } else if cancel {
                "Question cancelled."
            } else {
                "Answer submitted."
            },
        );
        // Clients that draw question cards show the answer as one too.
        let mut parts = self.transport.render(&summary, Format::Plain)?;
        if self.transport.capabilities().question_cards
            && let (Some(answered), Some(last)) = (answered, parts.last_mut())
        {
            last.payload["answered"] = serde_json::to_value(answered)?;
        }
        self.notice_parts(&update.destination, &parts)
    }

    /// The owner's answer to a dialog its card showed: the worker types it
    /// into the agent's terminal, once, and it counts as given only once the
    /// dialog closed. One typed that stayed open is the terminal's from then.
    fn answer_dialog(
        &mut self,
        index: usize,
        agent: &Agent,
        update: &Incoming,
        dialog: &vendetta_protocol::Dialog,
        answers: &[vendetta_protocol::Answer],
    ) -> Result<bool> {
        let key = agent.conversation_key.clone();
        // Left open: the card goes, nothing typed, until the owner's next
        // message finds the terminal still held.
        if let [answer] = answers
            && let ([label], None) = (answer.selected_options.as_slice(), &answer.custom_input)
            && let Some(index_of) = dialog
                .options
                .iter()
                .position(|option| &option.label == label)
            && dialog.leaves(&vendetta_protocol::DialogChoice::Option(index_of))
        {
            self.left_dialogs.insert(key.clone(), dialog.id.clone());
            self.state.topics[index].pending = None;
            self.state.topics[index].question_id = None;
            self.state.topics[index].question_pending = false;
            self.questions.remove(&key);
            self.dialogs.remove(&key);
            self.answered.insert(key);
            self.accept_input(update)?;
            self.clear_question_menus(index)?;
            let name = self.harnesses().name(agent.provider.as_str());
            return self
                .notice(
                    &update.destination,
                    &format!("Left it open in {name}'s terminal; your next message brings its buttons back."),
                )
                .map(|()| true);
        }
        let mut arguments = json!({"id": agent.id, "dialog_id": dialog.id});
        match answers {
            [answer] => match (answer.selected_options.as_slice(), &answer.custom_input) {
                ([label], None) => {
                    arguments["option"] = json!(
                        dialog
                            .options
                            .iter()
                            .position(|option| &option.label == label)
                            .context("Unknown dialog option")?
                    );
                }
                ([], Some(text)) => arguments["text"] = json!(text),
                _ => bail!("A dialog takes one answer"),
            },
            _ => bail!("A dialog takes one answer"),
        }
        let receipt = self.call("answer_agent_dialog", arguments)?;
        ensure!(
            receipt["id"] == agent.id,
            "Dialog answer receipt target changed"
        );
        if receipt["answered"] == true {
            self.question_answered(index, &key, update, false)?;
            return Ok(true);
        }
        self.state.topics[index].pending = None;
        if receipt["rejected"] == true {
            self.refuse_input(update, Refusal::AnswerRefused)?;
            match refused_as(&receipt["reason"]) {
                Some(answerable) => {
                    self.retire_menu(index, update, answerable.clone());
                    self.callback_refusal(update, unanswerable_notice(&answerable));
                }
                None if receipt["reason"] == "not_on_screen" => self.callback_refusal(
                    update,
                    "The dialog is not on the agent's screen right now. Nothing was typed.",
                ),
                None => {
                    self.callback_refusal(update, "That answer was refused. Nothing was typed.")
                }
            }
            self.sync_question(index, agent, true)?;
            return Ok(true);
        }
        ensure!(
            receipt["reason"] == "not_closed",
            "Dialog answer outcome is uncertain"
        );
        // Typed, and still open: the card goes, and the terminal answers it.
        self.state.topics[index].question_id = None;
        self.state.topics[index].question_pending = false;
        self.questions.remove(&key);
        self.dialogs.remove(&key);
        self.answered.insert(key);
        self.accept_input(update)?;
        self.clear_question_menus(index)?;
        let name = self.harnesses().name(agent.provider.as_str());
        self.callback_refusal(update, "The dialog is still open.");
        self.notice(
            &update.destination,
            &format!(
                "Your answer was typed into {name}'s terminal, but its dialog is still open. Answer it there."
            ),
        )?;
        Ok(true)
    }
}
