//! What an agent asks: todos, structured questions and their menus, and approvals with their buttons.

use super::notices::{Ask, OLDER, marked};
use super::waiting::Block;
use super::*;
use crate::app_wire::{Answerable, UnanswerableReason as Why, unanswerable_notice};
use crate::questions::Unfit;

/// How often in a row a message that waited may be refused by a terminal that
/// then reads as free, before it is told as refused.
const MAX_REFUSED_FREE: u32 = 5;

/// A worker's refusal `reason` as a card shows it; `None` when the card can
/// still be answered: the answer itself was refused, the refusal may pass
/// (a dialog not on screen yet), or it gave no reason.
fn refused_as(reason: &Value) -> Option<Answerable> {
    match reason.as_str()? {
        "exited" => Some(Answerable::message(Why::Exited)),
        "closed" => Some(Answerable::no_longer(Why::Closed)),
        "unreachable" | "unavailable" | "terminal_only" | "no_terminal" => {
            Some(Answerable::no_longer(Why::Unreachable))
        }
        _ => None,
    }
}

/// A dialog of the agent's terminal as the question its card asks.
fn asked_as(dialog: &vendetta_protocol::Dialog) -> Result<vendetta_protocol::Question> {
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
    Ok(question)
}

/// A slash command, which goes into the agent's terminal where its harness
/// has no other way for it.
pub(super) fn is_command(update: &Incoming) -> bool {
    update
        .text
        .as_deref()
        .is_some_and(|text| text.trim_start().starts_with('/'))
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

    /// The topic's open question menus and approvals lose their buttons, each
    /// saying how it can still be answered: the agent exited or restarted. A
    /// terminal dialog the chat was told of went with it.
    pub(super) fn retire_asks(&mut self, index: usize, answerable: Answerable) -> Result<()> {
        self.settle_dialog(index, vendetta_protocol::Dialog::closed_text)?;
        let Some(destination) = self.state.topics[index].destination.clone() else {
            return Ok(());
        };
        let menus = std::mem::take(&mut self.state.topics[index].question_menus);
        let approvals = std::mem::take(&mut self.state.topics[index].approvals);
        if menus.is_empty() && approvals.is_empty() {
            return Ok(());
        }
        // Forgotten before the cleanup, which is never retried.
        self.save()?;
        for id in menus {
            let _ = self
                .effect()?
                .clear_unanswerable(&destination, &id, answerable.clone());
        }
        for menu in approvals {
            let _ = self.effect()?.settle_approval(
                &destination,
                &menu.message,
                crate::app_wire::ApprovalDecision::Closed,
                (!menu.terminal).then(|| answerable.clone()),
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
        // which asks, or held a message.
        if !self.can(agent, Capability::NativeInteraction)
            && (agent.question_pending || self.screen_held.contains(&agent.conversation_key))
        {
            let (question, call, unread) = self.dialog_question(agent)?;
            return Ok(QuestionState {
                id: agent.id.clone(),
                question,
                call,
                images_supported: false,
                unread,
            });
        }
        let native = self.can(agent, Capability::NativeInteraction);
        if !native {
            // The question its terminal showed has ended, unseen.
            self.dialogs.remove(&agent.conversation_key);
            self.uncarded.remove(&agent.conversation_key);
        }
        if !native
            || !matches!(
                agent.state,
                AgentState::Idle | AgentState::Input | AgentState::Running
            )
        {
            return Ok(QuestionState {
                id: agent.id.clone(),
                question: None,
                call: None,
                images_supported: false,
                unread: false,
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
            (state.question, state.call, state.unread) = self.dialog_question(agent)?;
        }
        Ok(state)
    }

    /// A dialog the agent's terminal shows that its bridge did not raise
    /// (its harness's own confirmation, an MCP server's form, a panel or
    /// dialog someone opened there), as the question the owner answers here,
    /// in every chat: only one its terminal takes an answer to, and none the
    /// owner chose to leave open. With it the key of the call that asks it, where
    /// that is known. And whether the terminal could not be read:
    /// the question is then the one it last showed, which may still be open.
    fn dialog_question(
        &mut self,
        agent: &Agent,
    ) -> Result<(Option<vendetta_protocol::Question>, Option<String>, bool)> {
        let key = &agent.conversation_key;
        let screen = self.screen_held.contains(key);
        // A question its bridge asks is the bridge's to show.
        let native = agent.question_pending && self.can(agent, Capability::NativeInteraction);
        if (agent.state != AgentState::Input && !screen) || native {
            self.dialogs.remove(key);
            self.uncarded.remove(key);
            return Ok((None, None, false));
        }
        self.terminal_read
            .insert(key.clone(), std::time::Instant::now());
        let read = self.call(
            "read_agent_dialog",
            json!({"id": agent.id, "screen": screen}),
        )?;
        ensure!(read["id"] == agent.id, "Dialog target changed");
        if read["unread"] == true {
            let last = self.dialogs.get(key).map(asked_as).transpose()?;
            return Ok((last, None, true));
        }
        let dialog =
            serde_json::from_value::<Option<vendetta_protocol::Dialog>>(read["dialog"].clone())
                .ok()
                .flatten();
        // No dialog, and still not free: what waits there does so without a card.
        let why = serde_json::from_value(read["held"].clone()).ok();
        match why.filter(|_| read["dialog"].is_null()) {
            Some(why) => {
                self.uncarded.insert(key.clone(), why);
            }
            None => {
                self.uncarded.remove(key);
                // Closed, or a view the next message closes: what it held goes.
                if read["dialog"].is_null()
                    || dialog.as_ref().is_some_and(|dialog| dialog.is_panel())
                {
                    self.screen_held.remove(key);
                }
            }
        }
        let Some(dialog) = dialog
            .filter(|dialog| dialog.validate().is_ok() && dialog.answer.is_some())
            .filter(|dialog| self.left_dialogs.get(key) != Some(&dialog.id) && !dialog.is_panel())
        else {
            self.dialogs.remove(key);
            return Ok((None, None, false));
        };
        let question = asked_as(&dialog)?;
        self.dialogs.insert(key.clone(), dialog);
        let call = read["call"].as_str().map(str::to_owned);
        Ok((Some(question), call, false))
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
        let call = draft.call.clone();
        let id = draft.nonce().to_owned();
        self.unannounced.remove(key);
        let card = if self.transport.capabilities().question_cards {
            Some(serde_json::to_value(draft.card()?)?)
        } else {
            None
        };
        let again = self.asking(Ask::Question, destination, &id)?;
        let mut parts = self
            .transport
            .render(&marked(&text, again), Format::Question)?;
        let last = parts.last_mut().context("Question has no visible text")?;
        last.payload["reply_markup"] = markup;
        if let Some(card) = card {
            last.payload["question"] = card;
            last.payload["call"] = json!(call);
        }
        if self.notice_parts(destination, &parts)? {
            self.seen(Ask::Question, destination, &id)?;
        }
        Ok(())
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

    /// Whether the agent takes a message now, as its worker says; false when
    /// that is not known.
    pub(super) fn takes_input(&mut self, agent: &Agent) -> bool {
        self.input_block(agent).is_none()
    }

    /// Why the agent takes no message now; `None` when it takes one.
    pub(super) fn input_block(&mut self, agent: &Agent) -> Option<Block> {
        let read = self.call(
            "read_agent",
            json!({"id": agent.id, "lines": 1, "check_input": true}),
        );
        let checked = match read {
            Ok(checked) if checked["id"] == agent.id && checked["untrusted"] == true => checked,
            _ => return Some(Block::Unread),
        };
        let reason = &checked["input_blocked_reason"];
        (checked["input_ready"] != true || !reason.is_null())
            .then(|| Block::Reason(serde_json::from_value(reason.clone()).ok()))
    }

    /// Whether `update` goes past the card shown: one of the agent's terminal,
    /// where messages reach the agent another way (omp, OpenCode, a Codex on its
    /// background server). A press or a reply is the card's, and a slash
    /// command is typed.
    pub(super) fn goes_past_card(&mut self, agent: &Agent, update: &Incoming) -> bool {
        update.callback.is_none()
            && update.reply_to.is_none()
            && self.dialogs.contains_key(&agent.conversation_key)
            && !is_command(update)
            && self.takes_input(agent)
    }

    /// Whether a message, or a slash `command`, can only be typed into the
    /// agent's terminal, as its chat takes it: every command, and all that
    /// goes to a harness with no bridge.
    pub(super) fn typed(&mut self, agent: &Agent, command: bool) -> bool {
        command || !self.can(agent, Capability::NativeInteraction)
    }

    /// Whether a dialog of the agent's terminal is open as last read, or not
    /// known to have closed: what is typed there waits for a reading that
    /// shows it gone.
    pub(super) fn terminal_holds(&self, key: &str) -> bool {
        self.dialogs.contains_key(key) || self.screen_held.contains(key)
    }

    /// Whether the terminal of `key` is to be read again, whatever its agent
    /// tells: a card there may be answered or closed with no event, and what
    /// waits on it goes once it is.
    pub(super) fn terminal_due(&mut self, key: &str) -> bool {
        let waits = self.held_prompts.contains_key(key) || self.saved_waiting(key) > 0;
        if !waits {
            self.retried.remove(key);
            if self.uncarded.remove(key).is_some() {
                self.screen_held.remove(key);
            }
        }
        let every = if self.uncarded.contains_key(key) {
            self.uncarded_every
        } else if self.terminal_holds(key) && waits {
            return true;
        } else if self.terminal_holds(key) {
            self.card_every
        } else {
            self.terminal_read.remove(key);
            return false;
        };
        let read = self.terminal_read.get(key);
        read.is_none_or(|read| read.elapsed() >= every)
    }

    /// Says, once for a card, what waits on a terminal's dialog that cannot be
    /// checked for a while, and how to drop it.
    fn say_unread(&mut self, index: usize, agent: &Agent) -> Result<()> {
        let key = &agent.conversation_key;
        let Some(held) = self.held_prompts.get(key).map(|held| held.len()) else {
            self.unread_held.remove(key);
            return Ok(());
        };
        let since = self
            .unread_held
            .entry(key.clone())
            .or_insert_with(|| Some(std::time::Instant::now()));
        if since.is_none_or(|since| since.elapsed() < self.unread_wait) {
            return Ok(());
        }
        *since = None;
        let destination = self.state.topics[index]
            .destination
            .clone()
            .context("Unbound question topic")?;
        let name = self.harnesses().name(agent.provider.as_str());
        let waits = if held == 1 {
            "Your message waits".to_owned()
        } else {
            format!("Your {held} messages wait in order")
        };
        let first = self.held_prompts[key].first();
        let cancels = match first {
            Some(message) => self
                .effect()?
                .input_cancellable(&destination, &message)
                .unwrap_or(false),
            None => false,
        };
        let ends = waiting::stop_ends(agent);
        let drop = if cancels && ends {
            "Cancel on a message drops it; /stop drops all that waits and ends the agent"
        } else if cancels {
            "Cancel on a message drops it; /stop drops all that waits"
        } else if self.transport.capabilities().owner_chat && ends {
            "/stop drops what waits and ends the agent"
        } else if self.transport.capabilities().owner_chat {
            "/stop drops what waits"
        } else {
            "/stop, once the agent is idle, drops what waits"
        };
        // Said of the moment, so it stays true once the dialog can be checked.
        self.notice(
            &destination,
            &format!("{waits} until Vendetta sees the dialog in {name}'s terminal closed. It could not be checked just now. {drop}."),
        )
    }

    /// The agent's terminal held the owner's message: a dialog its bridge has
    /// just found. Its card, a left one's again; the message waits behind it as
    /// it came, a photo or voice note too, unless it is a press or reply, which
    /// is refused. One that no card can show is said instead. One closed since,
    /// or not read, lets the message go by the next retry. False for the plain
    /// refusal: it cannot wait, or was refused so again and again.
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
        let fresh = match self.discover() {
            Ok(agents) => {
                let fresh = agents.into_iter().find(|fresh| {
                    fresh.conversation_key == key && fresh.process_key == agent.process_key
                });
                if fresh.is_none() {
                    return Ok(false);
                }
                fresh
            }
            Err(_) => None,
        };
        let waits = self.holds_behind_approval(index, update);
        // What cannot be looked at is not known to be closed: the message
        // waits, as for a terminal that cannot be read.
        let asks = match &fresh {
            Some(fresh) => self.sync_question(index, fresh, false).unwrap_or(false),
            None => false,
        };
        self.active()?;
        let agent = fresh.as_ref().unwrap_or(agent);
        if !asks || !self.questions.contains_key(&key) {
            if !waits {
                return Ok(false);
            }
            let first = !self.held_prompts.contains_key(&key) && !self.retries(&key, update);
            let Some(why) = self.uncarded.get(&key).copied() else {
                let tried = self.retried.get(&key).map_or(0, |(_, times)| *times);
                if tried >= MAX_REFUSED_FREE {
                    return Ok(false);
                }
                self.hold(update, agent)?;
                return Ok(true);
            };
            self.found_held(&key);
            self.hold(update, agent)?;
            if first && self.held_prompts.contains_key(&key) {
                self.notice(
                    &update.destination,
                    &format!(
                        "Held: it goes once the agent's message box is free. {}",
                        why.message()
                    ),
                )?;
            }
            return Ok(true);
        }
        self.found_held(&key);
        if waits {
            self.hold_behind_question(update, agent)?;
        } else {
            self.refuse_input(update, Refusal::QuestionOpen)?;
        }
        self.show_question(&key, &update.destination)?;
        Ok(true)
    }

    /// Shows what a message saved in the worker of `agent` waits for: on the
    /// message, and as the card of a dialog that holds its terminal.
    pub(super) fn saved_waits(
        &mut self,
        key: &str,
        agent: &Agent,
        update: &Incoming,
        why: Option<vendetta_protocol::InputBlockReason>,
    ) -> Result<()> {
        let Some(why) = why else {
            return Ok(());
        };
        if let Some(message) = update.message_id.as_deref() {
            self.show_saved_why(&update.destination, message, Some(why));
        }
        let index = self
            .state
            .topics
            .iter()
            .position(|topic| topic.conversation_key == key && !topic.deleted);
        let Some(index) = index.filter(|_| why.holds_terminal()) else {
            return Ok(());
        };
        self.left_dialogs.remove(key);
        self.screen_held.insert(key.to_owned());
        let fresh = self.discover().ok().and_then(|agents| {
            agents.into_iter().find(|fresh| {
                fresh.conversation_key == key && fresh.process_key == agent.process_key
            })
        });
        if let Some(fresh) = fresh
            && self.sync_question(index, &fresh, false).unwrap_or(false)
            && self.questions.contains_key(key)
        {
            self.active()?;
            self.show_question(key, &update.destination)?;
        }
        Ok(())
    }

    /// Holds owner input sent while the agent waits on a question, shown
    /// waiting, until the question ends; `retry_held_prompts` sends it then,
    /// through every normal guard. Held only in memory, like a resume's.
    /// A chat that marks no message waiting (Telegram, Discord) says so.
    pub(super) fn hold_behind_question(&mut self, update: &Incoming, agent: &Agent) -> Result<()> {
        self.hold_behind(update, agent, "the question above is answered")
    }

    /// The same behind a permission dialog, until the call it asks about ends.
    pub(super) fn hold_behind_approval(&mut self, update: &Incoming, agent: &Agent) -> Result<()> {
        self.hold_behind(update, agent, "the call waiting for approval is done")
    }

    /// Holds a message the agent cannot take this moment for a reason that
    /// passes by itself (its state unknown, its bridge settling), nothing of it
    /// typed. One tried again and refused by an agent that reads ready is tried
    /// less and less often. False when it cannot wait.
    pub(super) fn hold_passing(
        &mut self,
        index: usize,
        update: &Incoming,
        agent: &Agent,
        block: Block,
    ) -> Result<bool> {
        if !self.holds_behind_approval(index, update) {
            return Ok(false);
        }
        let key = agent.conversation_key.clone();
        let tried = self.retries(&key, update).then(|| self.retried[&key].1);
        self.hold(update, agent)?;
        if let Some(held) = self.held_prompts.get_mut(&key) {
            held.wait.next_try = tried
                .filter(|times| *times > 0)
                .map(|times| Instant::now() + waiting::between_tries(self.retry_after, times));
            self.say_why(&key, agent, Some(block))?;
        }
        Ok(true)
    }

    /// Holds a message behind what `agent` reads now: its permission dialog, or
    /// a state that is not known this moment. False when it does neither.
    pub(super) fn hold_behind_state(
        &mut self,
        index: usize,
        update: &Incoming,
        agent: &Agent,
    ) -> Result<bool> {
        match agent.state {
            AgentState::Approval if self.holds_behind_approval(index, update) => {
                self.hold_behind_approval(update, agent)?;
                Ok(true)
            }
            AgentState::Unknown => self.hold_passing(index, update, agent, Block::Reason(None)),
            _ => Ok(false),
        }
    }

    /// Shows on each message held for `key` what it waits for, as `agent` reads
    /// now and its worker says (`block`). A chat that marks no message is told
    /// once of a wait that lasts, and once of one that may need the owner.
    pub(super) fn say_why(&mut self, key: &str, agent: &Agent, block: Option<Block>) -> Result<()> {
        use vendetta_protocol::InputBlockReason as Reason;
        let name = self.harnesses().name(agent.provider.as_str()).to_owned();
        let carded = self.questions.contains_key(key) || self.terminal_holds(key);
        let Some(held) = self.held_prompts.get_mut(key) else {
            return Ok(());
        };
        // These have a card or a notice of their own.
        let own = agent.question_pending || agent.state == AgentState::Approval || carded;
        if own {
            held.wait.since = None;
        }
        let since = (!own).then(|| *held.wait.since.get_or_insert_with(Instant::now));
        held.wait.stop_drops |= !own;
        let lasts = since.is_some_and(|since| since.elapsed() >= self.passing_wait);
        let ends = self.transport.capabilities().owner_chat && waiting::stop_ends(agent);
        let (what, passes) = match (agent.state, block) {
            _ if agent.question_pending => (format!("{name} asks a question"), false),
            (AgentState::Approval, _) => (waiting::words(&name, Some(Reason::Approval)), false),
            (AgentState::Limited, _) => (format!("{name} is at its usage limit"), false),
            (AgentState::Unknown, _) if lasts => {
                (format!("{name} does not say what it is doing"), true)
            }
            (AgentState::Unknown, _) => (format!("{name} is between two steps"), true),
            (_, Some(Block::Unread)) => (format!("Vendetta can't reach {name}"), true),
            (_, Some(Block::Reason(reason))) => {
                (waiting::words(&name, reason), waiting::passing(reason))
            }
            (_, None) => (waiting::words(&name, None), true),
        };
        self.waits_for(key, format!("Waiting: {what}"), passes, ends)
    }

    /// Shows on each message held for `key` `why` it waits, and tells a chat that marks none, once
    /// it lasts. `ends`: a `/stop` there ends the agent too.
    pub(super) fn waits_for(
        &mut self,
        key: &str,
        why: String,
        passes: bool,
        ends: bool,
    ) -> Result<()> {
        let Some(held) = self.held_prompts.get_mut(key) else {
            return Ok(());
        };
        let since = held.wait.since;
        let lasts = since.is_some_and(|since| since.elapsed() >= self.passing_wait);
        if held.wait.why.as_ref() != Some(&why) {
            held.wait.why = Some(why.clone());
            for update in held.updates.clone() {
                self.show_why(key, &update);
            }
        }
        let held = self.held_prompts.get_mut(key).unwrap();
        let told = &mut held.wait.told[usize::from(!passes)];
        if !lasts || std::mem::replace(told, true) {
            return Ok(());
        }
        let count = held.len();
        let first = held.updates.front().context("Empty held prompt queue")?;
        let (destination, message) = (first.destination.clone(), first.message_id.clone());
        // Its message says so already.
        if message.is_some_and(|message| self.shows_held(&destination, &message)) {
            return Ok(());
        }
        self.notice(&destination, &waiting::wait_line(&why, count, ends))
    }

    /// Shows on `update`, held for `key`, what it waits for.
    pub(super) fn show_why(&mut self, key: &str, update: &Incoming) {
        let why = self
            .held_prompts
            .get(key)
            .and_then(|held| held.wait.why.clone());
        if let (Some(why), Some(message)) = (why, update.message_id.as_deref())
            && let Some(transport) = self.effect_or_skip()
        {
            let _ = transport.input_waits(&update.destination, message, &why);
        }
    }

    /// Whether `update` is one that waited, tried again: its chat was told.
    pub(super) fn retries(&self, key: &str, update: &Incoming) -> bool {
        let tried = self.retried.get(key);
        tried.is_some_and(|(sequence, _)| *sequence == update.sequence)
    }

    /// The owner's next message brings back the card of a dialog they left open.
    pub(super) fn back_from_left(&mut self, key: &str, update: &Incoming) {
        if update.callback.is_none() && !self.retries(key, update) {
            self.left_dialogs.remove(key);
        }
    }

    /// Counts that `update`, which waited for `key`, is tried again.
    pub(super) fn retry(&mut self, key: &str, update: &Incoming) {
        let times = match self.retried.get(key) {
            Some((sequence, times)) if *sequence == update.sequence => times + 1,
            _ => 1,
        };
        self.retried
            .insert(key.to_owned(), (update.sequence, times));
    }

    /// What waits for `key` met something that holds it again: once that is
    /// over, it is tried at once.
    pub(super) fn blocked_again(&mut self, key: &str) {
        self.found_held(key);
        if let Some(held) = self.held_prompts.get_mut(key) {
            held.wait.next_try = None;
        }
    }

    /// What was tried again met something that does hold the terminal.
    fn found_held(&mut self, key: &str) {
        if let Some((_, times)) = self.retried.get_mut(key) {
            *times = 0;
        }
    }

    /// Whether `update` can wait behind the agent's permission dialog: any
    /// message of a chat that is the agent's, never a press or a question's
    /// answer.
    pub(super) fn holds_behind_approval(&self, index: usize, update: &Incoming) -> bool {
        update.callback.is_none()
            && update.reply_to.is_none()
            && self.chat_of(&self.state.topics[index], &update.destination)
    }

    fn hold_behind(&mut self, update: &Incoming, agent: &Agent, until: &str) -> Result<()> {
        if self.hold(update, agent)? || self.retries(&agent.conversation_key, update) {
            return Ok(());
        }
        self.notice(
            &update.destination,
            &if is_command(update) {
                format!("Held: it goes to the agent once {until}. Messages you send meanwhile wait behind it.")
            } else {
                format!("Held: it goes to the agent once {until}.")
            },
        )
    }

    /// Holds `update` until the agent's terminal takes it. Whether the chat
    /// shows that already: marked waiting, or refused, its queue full.
    fn hold(&mut self, update: &Incoming, agent: &Agent) -> Result<bool> {
        let key = agent.conversation_key.clone();
        if !self.hold_input(update, &key, &agent.process_key, "16 messages already wait for the agent. This one was not sent or held; send it again once they went.")? {
            return Ok(true);
        }
        self.show_held(update)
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
        let key = &agent.conversation_key;
        let state = match self.question_state(agent) {
            Ok(state) => state,
            // A reading that fails tells no more than one that finds the
            // terminal unread, and what waits for it is said the same.
            Err(error) => {
                if self.terminal_holds(key) {
                    self.say_unread(index, agent)?;
                }
                return Err(error);
            }
        };
        if state.unread {
            self.say_unread(index, agent)?;
            // Not known: the terminal's card stays until a reading says otherwise.
            if state.question.is_some() {
                return Ok(true);
            }
        } else if !self.terminal_holds(key)
            || !self.held_prompts.contains_key(key)
            || self.unread_held.get(key).is_some_and(Option::is_some)
        {
            // Told already, it is not told again for the same card.
            self.unread_held.remove(key);
        }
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
        let destination = self.state.topics[index].destination.clone();
        // Empty where the chat is only told that the agent asks.
        let asked = id.clone().unwrap_or_default();
        let mut again = false;
        if let Some(destination) = &destination {
            self.still_open(Ask::Question, destination, |open| pending && open == asked)?;
            again = self.due_again(Ask::Question, destination, &asked);
        }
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
                let dialog = self.dialogs.get(key).map(|dialog| dialog.answer);
                let harness = self.harnesses().get(agent.provider.as_str());
                let mut draft = if let Some(answer) = dialog {
                    let one_line = answer == Some(vendetta_protocol::DialogAnswer::Text);
                    Draft::dialog(question, harness, one_line)?
                } else {
                    Draft::new(question, harness)?
                };
                draft.call = state.call.filter(|call| bounded(call, 64));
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
            && (changed || pending_changed || again || self.unannounced.remove(key));
        if announce {
            let destination = destination.context("Unbound question topic")?;
            if self.questions.contains_key(key) {
                self.young_dialogs.remove(key);
                self.question_send(agent, |router| router.show_question(key, &destination))?;
            } else if self.not_drawn(agent) {
                self.unannounced.insert(key.clone());
            } else {
                self.young_dialogs.remove(key);
                let again = self.asking(Ask::Question, &destination, "")?;
                let text = marked(
                    if agent.owner_only {
                        "Agent waits at its harness's sign-in or setup screen. Complete it in its terminal."
                    } else {
                        "Agent has a structured question. This provider/session has no active native question bridge; answer in its terminal. Ordinary messages and photos will not be typed into the dialog."
                    },
                    again,
                );
                if self.question_send(agent, |router| router.status_notice(&destination, &text))? {
                    self.seen(Ask::Question, &destination, "")?;
                }
            }
        }
        Ok(pending)
    }

    /// Whether the question `agent` asks may only not be drawn yet, as its
    /// terminal, which alone shows it, is not known to for a moment.
    fn not_drawn(&mut self, agent: &Agent) -> bool {
        if agent.pane.is_empty() || self.can(agent, Capability::NativeInteraction) {
            return false;
        }
        let now = std::time::Instant::now();
        let young = self.young_dialogs.entry(agent.conversation_key.clone());
        let (_, since) = young.or_insert_with(|| (String::new(), now));
        since.elapsed() < self.dialog_drawn_wait
    }

    pub(super) fn request_reply(
        &mut self,
        destination: &Destination,
        text: &str,
    ) -> Result<Option<String>> {
        // Send the complete projection first, retaining the native force-reply prompt
        // as the final message so replies still bind to the exact question.
        if self.personal_destination(destination) {
            self.notice_parts(destination, &[])?;
        }
        self.say(destination, |transport| {
            let id = transport.request_reply(destination, text)?;
            ensure!(bounded(&id, 128), "Invalid question reply prompt receipt");
            Ok(id)
        })
    }

    /// Shows each permission dialog the agent has open, its subagents' too,
    /// on a card of its own, with Allow/Deny where the owner can answer it
    /// from here, and settles each once it closes. True while any is shown.
    pub(super) fn sync_approvals(&mut self, index: usize, agent: &Agent) -> Result<bool> {
        if !self.transport.capabilities().approval_buttons {
            return Ok(false);
        }
        let open: Vec<vendetta_protocol::relayed::Approval> = if agent.state == AgentState::Approval
        {
            let read = self.call("read_agent_approval", json!({"id": agent.id}))?;
            ensure!(read["id"] == agent.id, "Approval target changed");
            let told = read["approvals"].as_array().into_iter().flatten();
            told.filter_map(|open| serde_json::from_value(open.clone()).ok())
                .collect()
        } else {
            Vec::new()
        };
        let destination = self.state.topics[index]
            .destination
            .clone()
            .context("Unbound approval topic")?;
        self.still_open(Ask::Approval, &destination, |id| {
            // Without an id it is told of, while no card can show it.
            open.iter().any(|open| open.id == id) || (id.is_empty() && open.is_empty())
        })?;
        if open.is_empty() && self.state.topics[index].approvals.is_empty() {
            return Ok(false);
        }
        let (kept, closed): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.state.topics[index].approvals)
                .into_iter()
                .partition(|menu| {
                    menu.process_key == agent.process_key
                        && open.iter().any(|open| open.id == menu.id)
                });
        self.state.topics[index].approvals = kept;
        if !closed.is_empty() {
            // Forgotten before the cleanup, which is never retried.
            self.save()?;
        }
        for menu in closed {
            let why = if menu.process_key == agent.process_key {
                Why::Closed
            } else {
                Why::Restarted
            };
            // One the terminal alone answers never could be from here.
            let _ = self.effect()?.settle_approval(
                &destination,
                &menu.message,
                crate::app_wire::ApprovalDecision::Closed,
                (!menu.terminal).then(|| Answerable::no_longer(why)),
            );
        }
        for open in &open {
            let shown = self.state.topics[index]
                .approvals
                .iter()
                .position(|menu| menu.id == open.id);
            match shown {
                Some(at) => self.turn_approval(index, at, open)?,
                None => self.show_approval(index, agent, &destination, open)?,
            }
        }
        // One that may not have arrived is shown again as a card, not told.
        Ok(!open.is_empty())
    }

    /// Sends the card of `open`, and remembers its buttons.
    fn show_approval(
        &mut self,
        index: usize,
        agent: &Agent,
        destination: &Destination,
        open: &vendetta_protocol::relayed::Approval,
    ) -> Result<()> {
        if self.waits_again(Ask::Approval, destination, &open.id)
            && !self.due_again(Ask::Approval, destination, &open.id)
        {
            return Ok(());
        }
        let again = self.asking(Ask::Approval, destination, &open.id)?;
        let (token, parts) = self.approval_parts(open, again)?;
        let Some(message) =
            self.approval_send(agent, |router| router.say_card(destination, &parts))?
        else {
            return Ok(());
        };
        self.state.topics[index].approvals.push(ApprovalMenu {
            id: open.id.clone(),
            process_key: agent.process_key.clone(),
            message,
            token,
            terminal: open.terminal,
            always: open.always.is_some() && !open.terminal,
        });
        self.seen(Ask::Approval, destination, &open.id)?;
        self.save()
    }

    /// Tells the chat of an approval only the agent's terminal answers.
    pub(super) fn tell_approval(&mut self, agent: &Agent, destination: &Destination) -> Result<()> {
        let again = self.asking(Ask::Approval, destination, "")?;
        let text = match agent.headless {
            true => {
                "Agent needs approval. Answer it in the Vendetta app; messaging cannot approve or bypass it."
            }
            false => status(AgentState::Approval),
        };
        let text = marked(text, again);
        if self.approval_send(agent, |router| router.tell(destination, &text))? {
            self.seen(Ask::Approval, destination, "")?;
        }
        Ok(())
    }

    /// The card of `open` as its messages, the last holding it, its buttons
    /// bound to a new token.
    fn approval_parts(
        &self,
        open: &vendetta_protocol::relayed::Approval,
        again: bool,
    ) -> Result<(String, Vec<crate::transport::Rendered>)> {
        let token: String = crate::random_bytes::<16>()?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let text = marked(&approval_text(open), again);
        let mut parts = self.transport.render(&text, Format::Plain)?;
        let last = parts.last_mut().context("Approval has no visible text")?;
        last.payload["approval"] = serde_json::to_value(open.card())?;
        last.payload["call"] = json!(open.call);
        last.payload["deny_words"] = json!(open.words && !open.terminal);
        if !open.terminal {
            if let Some(says) = &open.always {
                last.payload["always"] = json!({"says": says, "data": format!("a:{token}:always")});
            }
            // A plan's own names: what presses Allow beside a line of a call
            // never approves a plan that isn't shown there.
            let [(allow, allows), (deny, denies)] = match open.plan {
                Some(_) => [("Approve", "approve"), ("Reject", "reject")],
                None => [("Allow once", "allow"), ("Deny", "deny")],
            };
            last.payload["reply_markup"] = json!({"inline_keyboard": [[
                {"text": allow, "callback_data": format!("a:{token}:{allows}")},
                {"text": deny, "callback_data": format!("a:{token}:{denies}")},
            ]]});
        }
        Ok((token, parts))
    }

    /// Shows `open` on the card it already has, once it is answerable here or
    /// no longer is: that card loses or gains its buttons.
    fn turn_approval(
        &mut self,
        index: usize,
        at: usize,
        open: &vendetta_protocol::relayed::Approval,
    ) -> Result<()> {
        if self.state.topics[index].approvals[at].terminal == open.terminal {
            return Ok(());
        }
        let destination = self.state.topics[index]
            .destination
            .clone()
            .context("Unbound approval topic")?;
        let (token, parts) = self.approval_parts(open, false)?;
        let menu = &mut self.state.topics[index].approvals[at];
        menu.token = token;
        menu.terminal = open.terminal;
        menu.always = open.always.is_some() && !open.terminal;
        let message = menu.message.clone();
        self.save()?;
        let last = parts.last().context("Approval has no visible text")?;
        let _ = self.effect()?.edit(&destination, &message, last);
        Ok(())
    }

    /// Tells the chat of a dialog the agent waits on in its terminal that no
    /// one can answer from here (its harness's own confirmations, an MCP
    /// server's request): what it asks and its choices. Recorded before it is
    /// sent, and told again only where that may not have arrived.
    pub(super) fn sync_dialog(&mut self, index: usize, agent: &Agent) -> Result<()> {
        let key = agent.conversation_key.clone();
        if agent.state != AgentState::Input || agent.question_pending {
            if !agent.question_pending {
                self.young_dialogs.remove(&key);
            }
            // A question, an approval or an unread session hides a dialog
            // that may still be open, and so may a terminal not known to be
            // free; any other state has none.
            return if !agent.question_pending
                && !self.terminal_holds(&key)
                && !matches!(
                    agent.state,
                    AgentState::Input | AgentState::Approval | AgentState::Unknown
                ) {
                self.settle_dialog(index, vendetta_protocol::Dialog::closed_text)
            } else {
                Ok(())
            };
        }
        let read = self.call("read_agent_dialog", json!({"id": agent.id}))?;
        ensure!(read["id"] == agent.id, "Dialog target changed");
        let open =
            serde_json::from_value::<Option<vendetta_protocol::Dialog>>(read["dialog"].clone())
                .ok()
                .flatten()
                .filter(|dialog| dialog.validate().is_ok());
        // Not known: what the chat was told of it stays. One only its bridge
        // tells of is told below, unless it had its card or notice, whose id
        // the screen may have given, or was left open.
        if read["unread"] == true
            && (open.is_none()
                || self.state.topics[index].dialog.is_some()
                || self.dialogs.contains_key(&key)
                || self.left_dialogs.contains_key(&key))
        {
            return Ok(());
        }
        let Some(open) = open else {
            self.young_dialogs.remove(&key);
            if let Some(destination) = self.state.topics[index].destination.clone() {
                self.still_open(Ask::Dialog, &destination, |_| false)?;
            }
            return Ok(());
        };
        // One the owner answers here is its question card instead; one they
        // left open is told of by their next message. A notice of it from
        // when only the terminal took an answer points to the card.
        if open.answer.is_some() {
            self.young_dialogs.remove(&key);
            return self.settle_dialog(
                index,
                if open.is_panel() {
                    vendetta_protocol::Dialog::panel_text
                } else {
                    vendetta_protocol::Dialog::moved_text
                },
            );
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
        let destination = self.state.topics[index]
            .destination
            .clone()
            .context("Unbound dialog topic")?;
        if self.state.topics[index]
            .dialog
            .as_ref()
            .is_some_and(|told| told.id == open.id && told.process_key == agent.process_key)
        {
            if !self.due_again(Ask::Dialog, &destination, &open.id) {
                return Ok(());
            }
        } else {
            // Another id is not another dialog: what the screen offers is part of it.
            self.settle_dialog(index, vendetta_protocol::Dialog::moved_text)?;
        }
        let again = self.asking(Ask::Dialog, &destination, &open.id)?;
        self.state.topics[index].dialog = Some(DialogNotice {
            id: open.id.clone(),
            process_key: agent.process_key.clone(),
            message: None,
        });
        self.save()?;
        let name = self.harnesses().name(agent.provider.as_str());
        let text = marked(&open.text(&name), again);
        let parts = self.transport.render(&text, Format::Plain)?;
        // The last part says to answer it there: the one closing edits.
        let Some(message) = self.say_card(&destination, &parts)? else {
            return Ok(());
        };
        if let Some(told) = &mut self.state.topics[index].dialog {
            told.message = Some(message);
        }
        self.seen(Ask::Dialog, &destination, &open.id)?;
        self.save()
    }

    /// The dialog the chat was told of closed, or is told below its notice
    /// now: `text` says which in place of asking for the terminal. Forgotten
    /// before the edit, which is never retried.
    fn settle_dialog(&mut self, index: usize, text: fn(&str) -> String) -> Result<()> {
        if let Some(destination) = self.state.topics[index].destination.clone() {
            self.still_open(Ask::Dialog, &destination, |_| false)?;
        }
        let Some(told) = self.state.topics[index].dialog.take() else {
            return Ok(());
        };
        self.save()?;
        let Some((destination, message)) = self.state.topics[index]
            .destination
            .clone()
            .zip(told.message)
        else {
            return Ok(());
        };
        let provider = self.state.topics[index].provider.clone();
        let name = self.harnesses().name(&provider);
        let text = text(&name);
        if let Some(part) = self.transport.render(&text, Format::Plain)?.first() {
            let _ = self.effect()?.edit(&destination, &message, part);
        }
        Ok(())
    }

    /// The owner's Allow or Deny for the exact dialog its buttons were shown
    /// for, once: the menu is forgotten before the answer goes out.
    pub(super) fn approval_callback(&mut self, update: &Incoming) -> Result<()> {
        let callback = update.callback.as_ref().context("Missing approval press")?;
        let fields: Vec<&str> = callback.data.split(':').collect();
        let always = fields.last() == Some(&"always");
        let (allow, plan) = match fields.as_slice() {
            ["a", _, "allow" | "always"] => (true, false),
            ["a", _, "deny"] => (false, false),
            ["a", _, "approve"] => (true, true),
            ["a", _, "reject"] => (false, true),
            _ => {
                self.callback_refusal(update, "Unknown approval control. Nothing was sent.");
                return Ok(());
            }
        };
        let words = update.secret_value.as_ref().map(|words| words.expose());
        if words.is_some() && allow {
            self.callback_refusal(update, "Words go only with a refusal. Nothing was sent.");
            return Ok(());
        }
        let token = fields[1];
        let pressed = self
            .state
            .topics
            .iter()
            .enumerate()
            .filter(|(_, topic)| topic.destination.as_ref() == Some(&update.destination))
            .find_map(|(index, topic)| {
                let mut menus = topic.approvals.iter();
                Some((index, menus.position(|menu| menu.token == token)?))
            });
        let Some((index, at)) = pressed else {
            // An older card, or one settled already, perhaps by an edit whose
            // outcome is unknown, which is never replayed.
            let shown = self.state.topics.iter().any(|topic| {
                topic.destination.as_ref() == Some(&update.destination)
                    && !topic.approvals.is_empty()
            });
            let again = self.any_unseen(Ask::Approval, &update.destination);
            self.callback_refusal(
                update,
                if shown || again {
                    OLDER
                } else {
                    "This approval is no longer open. Nothing was sent."
                },
            );
            return Ok(());
        };
        if always && !self.state.topics[index].approvals[at].always {
            self.callback_refusal(
                update,
                "Always allow was not offered for this approval. Nothing was sent.",
            );
            return Ok(());
        }
        let key = self.state.topics[index].conversation_key.clone();
        let listed = self.target(&key, false);
        // Its worker is away: the dialog may be as open as it was.
        if let Err(error) = &listed
            && let Some(refused) = sandboxes::refused(error)
        {
            self.callback_refusal(update, &format!("Nothing was sent. {refused}"));
            return Ok(());
        }
        let menu = self.state.topics[index].approvals.remove(at);
        let current = listed.ok().filter(|agent| {
            agent.process_key == menu.process_key && agent.state == AgentState::Approval
        });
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
        let mut asked = json!({"id": agent.id, "approval_id": menu.id, "allow": allow});
        if let Some(words) = words {
            asked["words"] = json!(words);
        }
        if always {
            asked["always"] = json!(true);
        }
        let answer = self.call("answer_agent_approval", asked);
        // Refused before it reached the agent: the card is as open as it was.
        if let Err(error) = &answer
            && let Some(refused) = sandboxes::refused(error)
        {
            let why = format!("Nothing was sent. {refused}");
            self.state.topics[index].approvals.insert(at, menu);
            self.save()?;
            self.callback_refusal(update, &why);
            return Ok(());
        }
        // Only the answer was refused, as while a plan's dialog is not on the
        // agent's screen: it can still be answered.
        if let Ok(receipt) = &answer
            && receipt["answered"] != true
            && receipt["reason"] == "invalid"
        {
            self.state.topics[index].approvals.insert(at, menu);
            self.save()?;
            self.callback_refusal(
                update,
                "The agent could not take that answer right now. Nothing was answered, and this is still open.",
            );
            return Ok(());
        }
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
                // Another still open keeps the agent waiting.
                if self.state.topics[index].approvals.is_empty() {
                    self.answered_approvals.insert(agent.process_key.clone());
                }
                self.callback_notice(
                    update,
                    match (plan, allow) {
                        (true, true) => "Approved",
                        (true, false) => "Rejected",
                        (false, true) if always => "Always allowed",
                        (false, true) => "Allowed",
                        (false, false) => "Denied",
                    },
                );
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

    /// An answer that was refused: its press says why, and one typed has it in
    /// the chat.
    fn answer_refusal(&mut self, update: &Incoming, text: &str) -> Result<()> {
        if update.callback.is_some() {
            self.callback_refusal(update, text);
            return Ok(());
        }
        self.notice(&update.destination, text)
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
        let key = &agent.conversation_key;
        self.back_from_left(key, update);
        let pending = self.sync_question(index, agent, false);
        let pending = self.input_preflight(update, pending)?;
        if pending && self.goes_past_card(agent, update) {
            return Ok(false);
        }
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
        let menus = &self.state.topics[index].question_menus;
        if let Some(callback) = &update.callback
            && !menus.is_empty()
            && !menus.contains(&callback.message_id)
        {
            self.refuse_input(update, Refusal::InvalidAnswer)?;
            self.callback_refusal(update, OLDER);
            return Ok(true);
        }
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
            Err(error) => {
                self.refuse_input(update, Refusal::InvalidAnswer)?;
                self.callback_refusal(
                    update,
                    "Question view changed. Use the latest question buttons.",
                );
                self.show_open_question(index, key, &update.destination)?;
                if update.callback.is_none() {
                    let why = error.downcast_ref::<Unfit>().map_or_else(
                        || "That text does not match the current reply prompt. Choose Other or Note again; nothing was submitted.".to_owned(),
                        |unfit| format!("{unfit} Nothing was submitted."),
                    );
                    self.notice(&update.destination, &why)?;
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
        if update.callback.is_some() {
            // The card pressed did arrive.
            self.seen(Ask::Question, &update.destination, &nonce)?;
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
                    match self.request_reply(&update.destination, &text)? {
                        Some(id) => id,
                        // What they write goes the same way as a reply to the menu.
                        None => menu.clone(),
                    }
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
                self.disown(update.sequence);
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
                            self.answer_refusal(update, unanswerable_notice(&answerable))?;
                        }
                        None => self.answer_refusal(
                            update,
                            "That answer was refused. Nothing was submitted.",
                        )?,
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
        let call = draft.and_then(|draft| draft.call.clone());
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
            last.payload["call"] = json!(call);
        }
        self.notice_parts(&update.destination, &parts).map(|_| ())
    }

    /// The owner's answer to a dialog its card showed: the worker types it
    /// into the agent's terminal, once, and it counts as given only once the
    /// dialog was seen closed. One not seen closing is the terminal's from then.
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
            // What waits goes once a reading shows it closed.
            if self.held_prompts.contains_key(&key) {
                self.screen_held.insert(key.clone());
            }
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
        let mut cancels = false;
        match answers {
            [answer] => match (answer.selected_options.as_slice(), &answer.custom_input) {
                ([label], None) => {
                    let mut options = dialog.options.iter();
                    let option = options
                        .position(|option| &option.label == label)
                        .context("Unknown dialog option")?;
                    cancels = dialog.cancels(&vendetta_protocol::DialogChoice::Option(option));
                    arguments["option"] = json!(option);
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
            self.question_answered(index, &key, update, cancels)?;
            // It may ask the next one, which changes nothing in its state.
            self.unannounced.insert(key);
            return Ok(true);
        }
        self.state.topics[index].pending = None;
        if receipt["rejected"] == true {
            self.refuse_input(update, Refusal::AnswerRefused)?;
            match refused_as(&receipt["reason"]) {
                Some(answerable) => {
                    self.retire_menu(index, update, answerable.clone());
                    self.answer_refusal(update, unanswerable_notice(&answerable))?;
                }
                None if receipt["reason"] == "not_on_screen" => self.answer_refusal(
                    update,
                    "The dialog is not on the agent's screen right now. Nothing was answered.",
                )?,
                None if receipt["reason"] == "not_taken" => self.answer_refusal(
                    update,
                    "The agent's terminal did not take that answer, and still asks. Answer it again.",
                )?,
                None if receipt["reason"] == "invalid_answer" => self.answer_refusal(
                    update,
                    "The dialog does not take that answer. Nothing was typed.",
                )?,
                None => {
                    let unknown = serde_json::from_value(receipt["reason"].clone())
                        .map(vendetta_protocol::InputBlockReason::message);
                    self.answer_refusal(
                        update,
                        &match unknown {
                            Ok(why) => format!("Nothing was typed. {why}"),
                            Err(_) => "That answer was refused. Nothing was typed.".to_owned(),
                        },
                    )?
                }
            }
            self.sync_question(index, agent, true)?;
            return Ok(true);
        }
        ensure!(
            receipt["reason"] == "not_closed",
            "Dialog answer outcome is uncertain"
        );
        // Typed, and not seen closing: the card goes, the terminal shows the
        // rest, and what waits goes once a reading shows it closed.
        if self.held_prompts.contains_key(&key) {
            self.screen_held.insert(key.clone());
        }
        self.state.topics[index].question_id = None;
        self.state.topics[index].question_pending = false;
        self.questions.remove(&key);
        self.dialogs.remove(&key);
        self.answered.insert(key);
        self.accept_input(update)?;
        self.clear_question_menus(index)?;
        let name = self.harnesses().name(agent.provider.as_str());
        self.callback_refusal(
            update,
            "Vendetta typed your answer but did not see the dialog close. Check the terminal.",
        );
        self.notice(
            &update.destination,
            &format!(
                "Vendetta typed your answer into {name}'s terminal but did not see the dialog close. Check the terminal."
            ),
        )?;
        Ok(true)
    }
}
