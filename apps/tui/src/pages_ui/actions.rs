//! Card actions menu, agent prompt, project color picker, and worker-side agent calls.
use super::{
    Allowing, Answered, Answers, Chosen, Entry, Item, MENU, Menu, Outcome, Picker, Prompt,
    SWATCH_ROW, Screen, list, text, worker::Worker,
};
use crate::{
    approvals::{self, Reading, Request},
    keys::Action,
    plugin_page::{self, Act},
};
use crossterm::event::{KeyCode, KeyEvent};
use serde_json::{Value, json};
use vendetta_protocol::relayed::Approval;

/// The items for an agent in overview `state`: each with its label and
/// whether it can act. Interrupt only while it runs, as in the apps; an
/// ended agent is restored or deleted from the history.
pub(crate) fn menu_items(state: &str) -> Vec<(Action, &'static str, bool)> {
    let ended = state == "exited";
    MENU.iter()
        .map(|&(action, label)| {
            let enabled = match action {
                Action::Confirm | Action::ProjectColor | Action::Close => true,
                _ if ended => false,
                Action::Interrupt => state == "running",
                _ => true,
            };
            let label = match action {
                Action::Confirm if ended => "Restore its conversation",
                Action::Close if ended => "Delete it from the history",
                _ => label,
            };
            (action, label, enabled)
        })
        .collect()
}

impl Screen {
    /// Reads the focused card's answers from its agent, when its node asks
    /// for them and they are not read since the agent last changed: a question
    /// or an approval may have been answered, or have opened, elsewhere.
    pub(super) fn read_answers(&mut self) {
        let Some(view) = &self.view else {
            return;
        };
        let Some(key) = view.focus.clone() else {
            return;
        };
        let asking = view
            .node(&key)
            .filter(|node| node["answers"] == true && node["kind"] == "agent")
            .map(|node| {
                (
                    node["agent"]["state"].clone(),
                    node["agent"]["updated_ms"].clone(),
                )
            });
        let Some(asking) = asking else {
            self.answers.take_if(|(at, _)| *at == key);
            return;
        };
        if self.reading.as_ref().is_some_and(|(at, _)| *at == key) {
            return;
        }
        let busy = self.answering.is_some() || self.allowing.is_some();
        let held = self.answers.as_ref().is_some_and(|(at, _)| *at == key);
        let failed = self
            .read_failed
            .is_some_and(|at| at.elapsed() < super::secrets::RETRY);
        if held && (busy || failed || self.read_as.as_ref() == Some(&asking)) {
            return;
        }
        let Some(agent) = self.chosen() else {
            return;
        };
        self.read_as = Some(asking);
        self.read_failed = None;
        let worker = self.worker.clone();
        let receiver = crate::background(move || read_answers(&worker, &agent));
        self.reading = Some((key, receiver));
    }

    /// Answers the focused card with its `n`th answer, once: its agent's
    /// open secrets request first, else its question or approval.
    pub(super) fn answer(&mut self, n: usize) {
        let Some(agent) = self.chosen() else {
            return;
        };
        if self.held(&agent.conversation_key) {
            self.status = Some((
                format!("{}'s card just changed; read it, then answer.", agent.title),
                true,
            ));
            return;
        }
        if let Some(ask) = self.asks.get(&agent.conversation_key) {
            let request = ask.request.clone();
            return self.decide(&request, n);
        }
        let answers = match &self.answers {
            Some((key, Ok(answers))) if *key == agent.key => answers.clone(),
            _ => {
                self.status = Some((
                    format!(
                        "{} has nothing to answer here; open it to answer.",
                        agent.title
                    ),
                    true,
                ));
                return;
            }
        };
        if self.answering.is_some() || n >= answers.labels().len() {
            return;
        }
        // Allowed at once only where its card says all of it.
        if let (Answers::Approval(request), 0) = (&answers, n)
            && !self.view.as_ref().is_some_and(|view| view.said.get())
        {
            self.allowing = Some(Allowing {
                agent,
                reading: Reading::new(&request.call),
                request: Request::clone(request),
            });
            return;
        }
        self.send_picked(agent, answers, n);
    }

    fn send_picked(&mut self, agent: Chosen, answers: Answers, n: usize) {
        // What was read before this answer is no longer so.
        self.reading = None;
        self.read_as = None;
        let worker = self.worker.clone();
        let receiver = crate::background(move || {
            let mut result = send_answer(&worker, &agent, &answers, n);
            // An agent may wait on another approval, a subagent's say; its card stays for it,
            // also where only the chat or the terminal answers it.
            let mut next = None;
            if let Answers::Approval(answered) = &answers
                && let Ok(mut open) = open_approvals(&worker, &agent)
            {
                open.retain(|open| open.id != answered.id);
                next = (!open.is_empty()).then(|| takes(&open));
                if let (Ok(said), Some(more)) = (&mut result, approvals::more_wait(open.iter())) {
                    said.push_str(&format!(" {more}"));
                }
            }
            Answered {
                key: agent.key,
                conversation: agent.conversation_key,
                result,
                next,
            }
        });
        self.answering = Some(receiver);
    }

    /// The keys over an approval read in full: it is allowed once its end was on screen.
    pub(super) fn allowing_key(&mut self, action: Option<Action>) {
        let Some(allowing) = &mut self.allowing else {
            return;
        };
        match action {
            Some(Action::Confirm) if allowing.reading.read() => {
                if let Some(Allowing { agent, request, .. }) = self.allowing.take()
                    && self.answering.is_none()
                {
                    self.send_picked(agent, Answers::Approval(Box::new(request)), 0);
                }
            }
            Some(Action::Cancel | Action::Quit) => self.allowing = None,
            action => allowing.reading.key(action),
        }
    }

    // MARK: Secrets

    /// A key while a confirmation is read: its yes counts once its end showed.
    pub(super) fn confirming_key(&mut self, action: Option<Action>) {
        let Some((_, reading)) = &mut self.confirming else {
            return;
        };
        match action {
            Some(Action::Confirm) if reading.read() => {
                // As it was read: a worker that came to the card since is not confirmed.
                if let Some((request, _)) = self.confirming.take()
                    && self.deciding.is_none()
                {
                    let yes =
                        crate::secrets_ui::Choice::Allow(vendetta_protocol::secrets::Scope::Once);
                    self.send_decision(request, yes);
                }
            }
            Some(Action::Cancel | Action::Quit) => self.confirming = None,
            action => reading.key(action),
        }
    }

    pub(super) fn open_menu(&mut self, at: Option<(u16, u16)>) {
        if self.shows_requests() {
            self.status = Some((
                "Answer it here by number; its agent is on the Overview.".into(),
                true,
            ));
            return;
        }
        let Some(key) = self.focus() else {
            self.status = Some(("Select an agent or a row for its actions.".into(), true));
            return;
        };
        let agent = self.chosen();
        let mut items: Vec<(Item, String, bool)> = agent
            .as_ref()
            .map(|agent| menu_items(&agent.state))
            .unwrap_or_default()
            .into_iter()
            .map(|(action, label, enabled)| (Item::Own(action), label.to_owned(), enabled))
            .collect();
        if let Some(agent) = &agent
            && !agent.project.is_empty()
        {
            items.push((
                Item::OpenProject(agent.project_title()),
                "Open project".to_owned(),
                true,
            ));
            items.push((
                Item::NewAgent(agent.project_title()),
                format!("New agent in {}", agent.project_title()),
                true,
            ));
        }
        let node = self.view.as_ref().and_then(|view| view.node(&key));
        for (index, action) in node
            .map(|node| list(&node["actions"]))
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            if let Some(on) = plugin_page::on(&action["on"]) {
                items.push((
                    Item::Plugin(index, on),
                    text(&action["label"]).to_owned(),
                    true,
                ));
            }
        }
        // The plugins' items for an agent's chat, as in the apps' chat menu,
        // before the card's own.
        if let Some(agent) = &agent
            && !agent.conversation_key.is_empty()
        {
            let live = agent.state != "exited";
            let at = items
                .iter()
                .position(|(item, _, _)| matches!(item, Item::Plugin(..)))
                .unwrap_or(items.len());
            let chats: Vec<(Item, String, bool)> = self
                .chat_items
                .iter()
                .enumerate()
                .filter(|(_, chat)| chat.live.is_none_or(|wanted| wanted == live))
                .map(|(index, chat)| (Item::Chat(index), chat.label.clone(), true))
                .collect();
            items.splice(at..at, chats);
        }
        if items.is_empty() {
            self.status = Some(("Select an agent or a row for its actions.".into(), true));
            return;
        }
        let selected = items
            .iter()
            .position(|(item, _, _)| *item == Item::Own(Action::Confirm))
            .unwrap_or_default();
        self.menu = Some(Menu {
            key,
            items,
            selected,
            at,
        });
    }

    /// Arrows move between the items that can act, Enter picks one, each
    /// item's own key picks it, and Esc closes the menu.
    pub(super) fn menu_key(&mut self, action: Option<Action>) -> Outcome {
        let Some(menu) = &mut self.menu else {
            return Outcome::Stay;
        };
        let count = menu.items.len();
        let can = |index: usize| menu.items[index].2;
        let step = |from: usize, forward: bool| {
            (1..=count)
                .map(|offset| {
                    if forward {
                        (from + offset) % count
                    } else {
                        (from + count - offset) % count
                    }
                })
                .find(|index| can(*index))
                .unwrap_or(from)
        };
        match action {
            Some(Action::Cancel | Action::Quit | Action::Actions) => self.menu = None,
            Some(Action::Down | Action::NextProject) => menu.selected = step(menu.selected, true),
            Some(Action::Up | Action::PreviousProject) => {
                menu.selected = step(menu.selected, false)
            }
            Some(Action::Confirm) => {
                let picked = menu.items[menu.selected.min(count - 1)].0.clone();
                return self.pick(picked);
            }
            Some(action)
                if menu
                    .items
                    .iter()
                    .any(|(item, _, enabled)| *item == Item::Own(action) && *enabled) =>
            {
                return self.pick(Item::Own(action));
            }
            _ => {}
        }
        Outcome::Stay
    }

    pub(super) fn pick(&mut self, item: Item) -> Outcome {
        let key = self.menu.take().map(|menu| menu.key);
        match item {
            Item::Own(action) => self.act(action),
            Item::OpenProject(project) => Outcome::Project(project),
            Item::NewAgent(project) => Outcome::NewAgent {
                project: Some(project),
                draft: None,
            },
            Item::Plugin(index, on) => {
                let plugin = self.shown.as_ref().map(|shown| shown.plugin.clone());
                let (Some(plugin), Some(key)) = (plugin, key) else {
                    return Outcome::Stay;
                };
                // An action that asks first asks.
                match self
                    .view
                    .as_ref()
                    .and_then(|view| view.action_act(&key, index))
                {
                    Some(act @ Act::Ask(..)) => self.run(act),
                    _ => self.follow(&plugin, on, &key, Some(index)),
                }
            }
            Item::Chat(index) => {
                let (Some(chat), Some(agent)) =
                    (self.chat_items.get(index).cloned(), self.chosen())
                else {
                    return Outcome::Stay;
                };
                self.call(
                    &chat.plugin,
                    json!({"plugin": chat.plugin, "node": chat.id,
                        "context": {"conversation_key": agent.conversation_key}}),
                );
                Outcome::Stay
            }
        }
    }

    /// What a card's keys do: open, message, interrupt, the project's
    /// colour, and the tree's stop, close, rename, schedule, and mute.
    pub(super) fn act(&mut self, action: Action) -> Outcome {
        if self.shows_requests() {
            self.status = Some((
                "Answer it here by number; its agent is on the Overview.".into(),
                true,
            ));
            return Outcome::Stay;
        }
        let Some(agent) = self.chosen() else {
            self.status = Some(("Select an agent first.".into(), true));
            return Outcome::Stay;
        };
        if agent.state == "exited"
            && !matches!(
                action,
                Action::Confirm | Action::ProjectColor | Action::Close
            )
        {
            self.status = Some((
                format!("{} has ended; open it to restore it.", agent.title),
                true,
            ));
            return Outcome::Stay;
        }
        match action {
            Action::Prompt => {
                self.prompt = Some(Prompt {
                    process_key: agent.process_key,
                    pid: agent.pid,
                    title: agent.title,
                    text: String::new(),
                    sending: None,
                })
            }
            Action::Interrupt => self.interrupt(agent),
            Action::ProjectColor => {
                let current = self
                    .colors
                    .get(&(agent.project.clone(), agent.person.clone()))
                    .copied()
                    .unwrap_or(0);
                self.picker = Some(Picker {
                    project: agent.project,
                    person: agent.person,
                    current,
                    selected: current,
                });
            }
            Action::Pin
            | Action::Restart
            | Action::SwitchHeadless
            | Action::Stop
            | Action::Close
            | Action::Rename
            | Action::Schedule
            | Action::Mute => {
                if let Some(entry) = self.entry() {
                    return Outcome::Act(action, entry);
                }
            }
            Action::Confirm => {
                if let Some(entry) = self.entry() {
                    return Outcome::Open(entry);
                }
            }
            _ => {}
        }
        Outcome::Stay
    }

    pub(super) fn interrupt(&mut self, agent: Chosen) {
        if agent.state != "running" {
            self.status = Some((
                format!("{} isn't working on a turn; nothing was sent.", agent.title),
                true,
            ));
            return;
        }
        if self.interrupting.is_some() {
            return;
        }
        let worker = self.worker.clone();
        self.status = Some((format!("Interrupting {}…", agent.title), false));
        let receiver = crate::background(move || {
            interrupt(&worker, &agent.process_key, agent.pid, &agent.title)
        });
        self.interrupting = Some(receiver);
    }

    pub(super) fn prompt_key(&mut self, key: KeyEvent, action: Option<Action>) {
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        if prompt.sending.is_some() {
            return;
        }
        if let KeyCode::Char(character) = key.code
            && crate::keys::plain(&key)
        {
            prompt.text.push(character);
            return;
        }
        match action {
            Some(Action::Cancel) => self.prompt = None,
            Some(Action::Confirm) => self.send(),
            Some(Action::Backspace) => {
                prompt.text.pop();
            }
            Some(Action::ClearInput) => prompt.text.clear(),
            _ => {}
        }
    }

    pub(super) fn send(&mut self) {
        let worker = self.worker.clone();
        let Some(prompt) = &mut self.prompt else {
            return;
        };
        let text = prompt.text.trim().to_owned();
        if text.is_empty() || prompt.sending.is_some() {
            return;
        }
        let (process, pid, title) = (prompt.process_key.clone(), prompt.pid, prompt.title.clone());
        let receiver = crate::background(move || deliver(&worker, &process, pid, &title, &text));
        prompt.sending = Some(receiver);
    }

    /// Arrows move between the colours, a row of six up or down; Enter
    /// gives the project the chosen one through `canvas_color`.
    pub(super) fn picker_key(&mut self, action: Option<Action>) {
        let Some(picker) = &mut self.picker else {
            return;
        };
        let step = |by: i32| (i32::from(picker.selected) + by).rem_euclid(12) as u8;
        let row = i32::from(SWATCH_ROW);
        picker.selected = match action {
            Some(Action::Collapse | Action::PreviousProject) => step(-1),
            Some(Action::Expand | Action::NextProject) => step(1),
            Some(Action::Up) => step(-row),
            Some(Action::Down) => step(row),
            Some(Action::Confirm) => return self.apply_color(),
            Some(Action::Cancel | Action::Quit | Action::ProjectColor) => {
                self.picker = None;
                return;
            }
            _ => return,
        };
    }

    pub(super) fn apply_color(&mut self) {
        let Some(picker) = self.picker.take() else {
            return;
        };
        if picker.selected == picker.current {
            return;
        }
        let mut arguments = json!({"project": picker.project, "color": picker.selected});
        if let Some(person) = &picker.person {
            arguments["person"] = json!(person);
        }
        // Shown at once; the reader's next colours confirm it.
        self.colors
            .insert((picker.project, picker.person), picker.selected);
        let worker = self.worker.clone();
        let receiver = crate::background(move || {
            worker
                .call("canvas_color", arguments)
                .map(|_| json!({}))
                .map_err(|error| format!("The color was not saved: {error}"))
        });
        self.calls.push((String::new(), None, receiver));
        let _ = self.refresh.try_send(());
    }
}

/// An agent's PID, or a sandbox agent's handle, as the tree lists it.
pub(super) fn agent_pid(agent: &Value) -> u32 {
    if agent["sandbox"].is_object() {
        crate::sandboxes_ui::handle(text(&agent["process_key"]))
    } else {
        agent["pid"].as_u64().unwrap_or_default() as u32
    }
}

/// This connection's handle for a live agent, by its process.
pub(super) fn handle(worker: &Worker, process: &str, pid: u32) -> Result<String, String> {
    let listed = worker.call("list_agents", json!({}))?;
    list(&listed["agents"])
        .iter()
        .find(|agent| agent["process_key"] == process && agent["pid"] == pid)
        .and_then(|agent| agent["id"].as_str())
        .map(str::to_owned)
        .ok_or_else(|| "That agent is gone.".to_owned())
}

/// The approvals `agent` has open, its subagents' too, oldest first.
fn open_approvals(worker: &Worker, agent: &Chosen) -> Result<Vec<Approval>, String> {
    let id = handle(worker, &agent.process_key, agent.pid)?;
    let read = worker.call("read_agent_approval", json!({"id": id}))?;
    serde_json::from_value(read["approvals"].clone())
        .map_err(|error| format!("Its approval could not be read: {error}"))
}

/// What a card takes for these: the two answers of the oldest all known here.
fn takes(open: &[Approval]) -> Answers {
    open.iter()
        .filter(|approval| !approval.terminal)
        .map(Request::of)
        .find(|request| request.call.partial.is_none())
        .map_or(Answers::Elsewhere, |mut request| {
            request.waiting = open.len();
            Answers::Approval(Box::new(request))
        })
}

/// What the focused card can be answered with here: one question's
/// options, picked at once, or the two answers of the oldest approval all known.
pub(super) fn read_answers(worker: &Worker, agent: &Chosen) -> Result<Answers, String> {
    if agent.state == "approval" {
        return Ok(takes(&open_approvals(worker, agent)?));
    }
    let id = handle(worker, &agent.process_key, agent.pid)?;
    let read = worker.call("read_agent_question", json!({"id": id}))?;
    let question = &read["question"];
    let items = list(&question["questions"]);
    match items {
        [item] if item["multi"] != true && !list(&item["options"]).is_empty() => {
            Ok(Answers::Question {
                question: text(&question["id"]).to_owned(),
                item: text(&item["id"]).to_owned(),
                options: list(&item["options"])
                    .iter()
                    .take(9)
                    .map(|option| text(&option["label"]).to_owned())
                    .collect(),
            })
        }
        _ => Ok(Answers::Elsewhere),
    }
}

/// Sends the `n`th answer: once, never again when unconfirmed.
pub(super) fn send_answer(
    worker: &Worker,
    agent: &Chosen,
    answers: &Answers,
    n: usize,
) -> Result<String, String> {
    let id = handle(worker, &agent.process_key, agent.pid)
        .map_err(|error| format!("Nothing was sent: {error}"))?;
    let unconfirmed = |error: String| {
        format!(
            "The worker did not confirm the answer, so it may have arrived; it was not sent again: {error}"
        )
    };
    match answers {
        Answers::Question {
            question,
            item,
            options,
        } => {
            let reply = worker
                .call(
                    "answer_agent_question",
                    json!({"id": id, "question_id": question,
                        "answers": [{"id": item, "selected_options": [options[n]]}]}),
                )
                .map_err(unconfirmed)?;
            if reply["submitted"] == true {
                Ok(format!("Answered {}: {}.", agent.title, options[n]))
            } else {
                Err(format!(
                    "{} no longer asks that; nothing was sent.",
                    agent.title
                ))
            }
        }
        Answers::Approval(request) => {
            let allow = n == 0;
            let reply = worker
                .call(
                    "answer_agent_approval",
                    json!({"id": id, "approval_id": request.id, "allow": allow}),
                )
                .map_err(unconfirmed)?;
            if reply["answered"] == true {
                Ok(if allow {
                    format!("Approved for {}.", agent.title)
                } else {
                    format!("Denied for {}.", agent.title)
                })
            } else {
                Err(format!("{} no longer waits on that approval.", agent.title))
            }
        }
        Answers::Elsewhere => Err("Open it to answer.".into()),
    }
}

pub(super) fn deliver(
    worker: &Worker,
    process: &str,
    pid: u32,
    title: &str,
    text: &str,
) -> Result<String, (String, bool)> {
    let id = handle(worker, process, pid)
        .map_err(|_| (format!("{title} is gone; nothing was sent."), true))?;
    send_text(worker, &id, text).map(|_| format!("Sent to {title}."))
}

/// Sends `text` to the live agent `id` once: a refusal says why and keeps
/// it to send again; an unconfirmed send is never sent again.
pub(super) fn send_text(worker: &Worker, id: &str, text: &str) -> Result<(), (String, bool)> {
    match worker.call("send_message", json!({"id": id, "text": text})) {
        Ok(reply) if reply["submitted"] == true => Ok(()),
        Ok(reply) => {
            use vendetta_protocol::InputBlockReason;
            let why =
                InputBlockReason::told(&reply).unwrap_or(InputBlockReason::Unavailable.message());
            Err((format!("Not sent: {why}"), true))
        }
        Err(error) => Err((
            format!(
                "The worker did not confirm the message, so it may have arrived; it was not sent again: {error}"
            ),
            false,
        )),
    }
}

/// Ends the running turn of the live agent running as `process` through the
/// worker's `interrupt_agent`, as Escape does in its terminal. The worker's
/// state is checked first, so an idle agent, a question, or an approval gets
/// nothing; a refusal sent nothing, and an unconfirmed interrupt is never
/// sent again.
pub(super) fn interrupt(
    worker: &Worker,
    process: &str,
    pid: u32,
    title: &str,
) -> Result<String, String> {
    use vendetta_protocol::InputBlockReason;
    let refused = |reason: InputBlockReason| format!("Not interrupted: {}", reason.stop_message());
    let listed = worker
        .call("list_agents", json!({}))
        .map_err(|error| format!("Nothing was sent: {error}"))?;
    let agent = list(&listed["agents"])
        .iter()
        .find(|agent| agent["process_key"] == process && agent["pid"] == pid)
        .ok_or_else(|| format!("{title} is gone; nothing was sent."))?;
    match text(&agent["state"]) {
        _ if agent["question_pending"] == true => {
            return Err(refused(InputBlockReason::QuestionPending));
        }
        "running" => {}
        "approval" => return Err(refused(InputBlockReason::Approval)),
        "input" => return Err(refused(InputBlockReason::QuestionPending)),
        _ => return Err(refused(InputBlockReason::NotRunning)),
    }
    let id = text(&agent["id"]);
    match worker.call("interrupt_agent", json!({"id": id})) {
        Ok(reply) if reply["id"] == id && reply["interrupt_sent"] == true => {
            Ok(format!("Interrupted {title}."))
        }
        Ok(reply) if reply["id"] == id && reply["rejected"] == true => Err(refused(
            serde_json::from_value(reply["reason"].clone())
                .unwrap_or(InputBlockReason::Unavailable),
        )),
        Ok(_) => Err(format!(
            "The worker's reply did not say whether {title} was interrupted; it was not sent again."
        )),
        Err(error) => Err(format!(
            "The worker did not confirm the interrupt, so it may have arrived; it was not sent again: {error}"
        )),
    }
}

/// The live agent whose chat in the apps is `topic`, as the plugins that
/// bind chats to conversations say.
pub(super) fn chat_agent(worker: &Worker, topic: &str) -> Result<Entry, String> {
    let services = worker.call("services", json!({}))?;
    let binders: Vec<String> = list(&services["services"])
        .iter()
        .filter(|service| {
            list(&service["methods"]).iter().any(|method| {
                method["name"] == vendetta_protocol::services::BOUND_TOPICS
                    && list(&method["callers"])
                        .iter()
                        .any(|caller| caller == "owner")
            })
        })
        .filter_map(|service| service["name"].as_str().map(str::to_owned))
        .collect();
    let agents = worker.call("list_agents", json!({}))?;
    for agent in list(&agents["agents"]) {
        let (conversation, process) = (
            text(&agent["conversation_key"]),
            text(&agent["process_key"]),
        );
        if conversation.is_empty() || process.is_empty() {
            continue;
        }
        for service in &binders {
            let Ok(answer) = worker.call(
                "service_call",
                json!({"service": service, "method": vendetta_protocol::services::BOUND_TOPICS,
                    "args": {"conversation_key": conversation, "process_key": process}}),
            ) else {
                continue;
            };
            let topics = if answer["topics"].is_array() {
                &answer["topics"]
            } else {
                &answer["result"]["topics"]
            };
            let bound = list(topics).iter().any(|bound| {
                bound["destination"]["thread"] == topic
                    && (bound["platform"] == "app" || bound["destination"]["channel"] == "app")
            });
            if bound {
                return Ok(Entry::Agent {
                    pid: agent_pid(agent),
                    provider: text(&agent["provider"]).to_owned(),
                    pane: text(&agent["pane"]).to_owned(),
                    exited: false,
                });
            }
        }
    }
    Err("That chat's agent isn't running here.".into())
}
