//! An agy without a terminal, `agy acp`, as [`vendetta_keeper::keep`] keeps it: the Agent Client
//! Protocol, one JSON-RPC object a line. Each line of agy's goes through [`Keeper::heard`], each
//! command of the worker's through [`Keeper::asked`]; what agy's lines leave out is read from the
//! conversation's transcript ([`crate::tail`]).
//!
//! Another keeper may take over ([`Speaker::taken_over`]). `session/load` and `session/resume` would
//! cancel the turn, so it asks agy nothing of the conversation: it goes on from the notes.

mod asks;
mod choices;
mod live;
pub(crate) mod start;
#[cfg(test)]
mod tests;
mod turns;
mod work;

use crate::faults::{self, Fault};
use crate::tail::Tail;
use anyhow::Result;
use choices::Settled;
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};
use turns::End;
use vendetta_harness::Plugin;
use vendetta_harness::native::{Running, Usage};
use vendetta_harness::usage::ContextUse;
use vendetta_harness::wire::{MAX_COMMANDS, MAX_DESCRIPTION_CHARS, Reported, valid_name};
use vendetta_keeper::again::{Again, CONTINUE};
use vendetta_keeper::host::{Harness, Host};
use vendetta_keeper::keep::Speaker;
use vendetta_keeper::wire::{Hit, Settlement};
use vendetta_protocol::State;

/// What the record asks of agy.
#[derive(Default)]
pub struct Own {
    /// The model and effort its server names.
    running: Option<Running>,
}

impl Harness for Own {
    fn command_time(command: &Value, slash: bool) -> Duration {
        match (slash, command["op"] == "interrupt") {
            (true, _) => vendetta_protocol::deadline("AGY_SLASH", Duration::from_secs(8)),
            (_, true) => Duration::from_secs(5),
            _ => Duration::from_secs(2),
        }
    }
    fn running(&self, _config: Option<&Path>) -> Option<Running> {
        self.running.clone()
    }
}

/// What every part works with.
type Desk = vendetta_keeper::keep::Desk<Own>;

/// The ids of the two requests that open the conversation.
const HELLO: &str = "i";
const SESSION: &str = "s";

fn request(id: &str, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

/// The answer to agy's request `id`.
fn answer(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

#[derive(PartialEq)]
enum Phase {
    /// agy was asked what it is.
    Hello,
    /// For the conversation.
    Session,
    /// For the model, effort and mode it was started with.
    Choices,
    Open,
}

pub struct Keeper {
    desk: Desk,
    phase: Phase,
    /// agy ran before this keeper, which has not heard from it yet.
    joining: bool,
    /// Why this agy cannot be kept, once known.
    unfit: Option<String>,
    /// What to ask for once agy said what it is: the conversation, new where it is empty, and its
    /// model, effort and mode.
    session: String,
    wanted: [Option<String>; 3],
    /// Where the transcript of a resumed conversation ended before this agy.
    before: u64,
    tail: Tail,
    /// What agy said of a fault, until it goes on.
    fault: Option<String>,
    choices: choices::Choices,
    turns: turns::Turns,
    work: work::Work,
    asks: asks::Asked,
    live: live::Live,
    again: Again,
    /// The fault that cut off the turn `again` is to go on with.
    cut_off: Option<String>,
}

/// The keeper's program: `keep …`.
pub fn run(arguments: &[String]) -> Result<()> {
    vendetta_keeper::keep::run::<Keeper>(arguments)
}

impl Keeper {
    fn new(host: Host<Own>, before: u64) -> Self {
        let mut desk = Desk::new(host);
        desk.snapshot().live = true;
        let params = json!({
            "protocolVersion": 1,
            "clientCapabilities": {"elicitation": {"form": {}}},
            "clientInfo": {"name": "vendetta", "version": "1"},
        });
        desk.out.push(request(HELLO, "initialize", params));
        Self {
            desk,
            phase: Phase::Hello,
            joining: false,
            unfit: None,
            session: String::new(),
            wanted: Default::default(),
            before,
            tail: Default::default(),
            fault: None,
            choices: Default::default(),
            turns: Default::default(),
            work: Default::default(),
            asks: Default::default(),
            live: Default::default(),
            again: Default::default(),
            cut_off: None,
        }
    }

    /// agy said what it is.
    fn greeted(&mut self, line: &Value) {
        if let Err(why) = start::fits(&line["result"]) {
            self.unfit = Some(why);
            return;
        }
        if std::mem::take(&mut self.joining) {
            let mut rows = Tail::of(&self.desk.host.identity.session_id, self.work.calls_at);
            self.asks.rejoined(&mut self.desk, &self.work, &mut rows);
            return self.opened();
        }
        let folder = std::env::current_dir().unwrap_or_default();
        let mut params = json!({"cwd": folder, "mcpServers": []});
        let method = match self.session.is_empty() {
            true => "session/new",
            false => {
                params["sessionId"] = json!(self.session);
                "session/resume"
            }
        };
        self.desk.out.push(request(SESSION, method, params));
        self.phase = Phase::Session;
    }

    /// agy opened the conversation, or did not.
    fn began(&mut self, line: &Value) {
        if let Some(error) = line.get("error") {
            self.unfit = Some(match faults::answered(error) {
                Fault::Failed(cause) if cause.contains("login") => start::SIGNED_OUT.to_owned(),
                Fault::Limit(None) => faults::LIMIT.to_owned(),
                Fault::Limit(Some(after)) => {
                    let minutes = after.as_secs().div_ceil(60);
                    format!(
                        "{} It resets in {} h {} min.",
                        faults::LIMIT,
                        minutes / 60,
                        minutes % 60
                    )
                }
                Fault::Failed(_) | Fault::Passing(_) if !self.session.is_empty() => {
                    "Antigravity can't open this conversation: it may be deleted".to_owned()
                }
                Fault::Failed(cause) | Fault::Passing(cause) => {
                    format!("Antigravity started no conversation: {cause}")
                }
            });
            return;
        }
        let result = &line["result"];
        let said = result["sessionId"].as_str().unwrap_or(&self.session);
        if !crate::valid_id(said) || !self.session.is_empty() && said != self.session {
            self.unfit = Some("Antigravity did not name its conversation".into());
            return;
        }
        let desk = &mut self.desk;
        desk.host.named(said);
        self.tail = Tail::of(said, self.before);
        self.choices.told(desk, &result["configOptions"]);
        let wanted = self.wanted.each_ref().map(Option::as_deref);
        self.choices.ask(desk, wanted, None);
        self.phase = Phase::Choices;
        if !self.choices.waits() {
            self.opened();
        }
    }

    fn opened(&mut self) {
        self.phase = Phase::Open;
        let snapshot = self.desk.snapshot();
        snapshot.keeps_ids = true;
        snapshot.can_submit = true;
    }

    /// An answer of agy's to what was asked under `id`.
    fn answered(&mut self, id: &str, line: &Value) {
        if id == HELLO && self.phase == Phase::Hello {
            self.greeted(line);
        } else if id == SESSION && self.phase == Phase::Session {
            self.began(line);
        } else if id.starts_with(choices::REQUEST) {
            match self.choices.answered(&mut self.desk, id, line) {
                Settled::Not => {}
                Settled::Opening(Ok(())) => self.opened(),
                Settled::Opening(Err(why)) => self.unfit = Some(why),
                Settled::Command(command, result) => {
                    self.turns.chose(&mut self.desk, &command, result);
                }
            }
        } else if let Some(prompt) = id.strip_prefix(turns::REQUEST)
            && let Some(end) = self.turns.answered(&mut self.desk, prompt, line)
        {
            self.ended(end);
        }
    }

    /// The turn is over.
    fn ended(&mut self, end: End) {
        // agy's answer may have crossed the owner's Stop.
        let end = match self.turns.stops() {
            true => End::Stopped,
            false => end,
        };
        let fault = self.fault.take().map(|said| faults::fault(&said));
        let whole = matches!(end, End::Done) && fault.is_none();
        let fault = match end {
            End::Failed(fault) => Some(fault),
            End::Done => fault,
            End::Stopped => None,
        };
        let desk = &mut self.desk;
        desk.running = false;
        match fault {
            // The message that waits goes on in its place.
            Some(Fault::Passing(cause)) if !self.turns.holds() => {
                match self.again.failed(Instant::now()) {
                    true => self.cut_off = Some(cause),
                    false => desk.snapshot().turn_error = Some(cause),
                }
            }
            fault => {
                self.again.over();
                match fault {
                    Some(Fault::Limit(after)) => {
                        let message = faults::LIMIT.to_owned();
                        let hit = Hit { message };
                        desk.host.limit_resets = Some((hit.clone(), after.map(faults::resets_ms)));
                        desk.snapshot().limit = Some(hit);
                    }
                    Some(Fault::Failed(cause)) => desk.snapshot().turn_error = Some(cause),
                    Some(Fault::Passing(_)) | None => {}
                }
            }
        }
        if whole && self.turns.compacts() {
            // How much is left is told with the next step.
            desk.snapshot().usage = None;
        }
        self.over(whole);
    }

    /// Nothing of the turn goes on; what waited for its end begins the next one.
    fn over(&mut self, whole: bool) {
        self.live.ended();
        let whole = whole && !self.turns.holds();
        self.asks.ended(&mut self.desk, whole, &self.tail);
        self.turns.ended(&mut self.desk);
        if self.desk.running {
            self.begins();
        }
    }

    /// agy is at work.
    fn works(&mut self) {
        let desk = &mut self.desk;
        self.fault = None;
        self.turns.works(desk);
        if !std::mem::replace(&mut desk.running, true) {
            self.begins();
        }
    }

    /// A turn begins: what the last one ended with is over.
    fn begins(&mut self) {
        self.asks.passed();
        self.again.begins();
        let snapshot = self.desk.snapshot();
        (snapshot.limit, snapshot.turn_error) = (None, None);
    }

    /// A step ended, and what waits may join before the next.
    fn boundary(&mut self) {
        if self.desk.running && !self.asks.waits() {
            self.turns.boundary(&mut self.desk);
        }
    }

    /// Reads on in the transcript. Whether there was more.
    fn follow(&mut self) -> bool {
        let rows = self.tail.read();
        for row in &rows {
            let (desk, value) = (&mut self.desk, &row.value);
            let step = value["step_index"].as_u64().unwrap_or_default();
            self.work.row(desk, row);
            if let Some(text) = crate::Agy.user_text(value) {
                self.turns.row(desk, &row.id, &text);
                desk.snapshot().turn = Some(format!("step-{step}"));
            } else if crate::Agy.is_continuation(value) {
                self.turns.row(desk, &row.id, CONTINUE);
            } else if value["type"] == "PLANNER_RESPONSE" {
                self.live.row(desk, step, &row.id, value);
            }
        }
        // agy keeps a prompt open while a command of its runs in the background, and answers none
        // where the end of one woke it.
        let rests = self.work.finished() && self.turns.rowed();
        if !rows.is_empty() && self.desk.running && rests {
            if !self.turns.open() {
                self.ended(End::Done);
            } else if self.work.beside() {
                self.desk.running = false;
                self.over(true);
            }
        }
        !rows.is_empty()
    }

    /// What agy tells of the conversation. Whether it was more than words of a reply.
    fn update(&mut self, update: &Value) -> bool {
        let kind = update["sessionUpdate"].as_str().unwrap_or_default();
        let call = update["toolCallId"].as_str().unwrap_or_default();
        // A sub-agent's call: its own conversation tells of it.
        let child = call.contains(':');
        match kind {
            "agent_message_chunk" | "agent_thought_chunk" => return self.wrote(kind, update),
            "tool_call" if !child => {
                if self.work.called(update) {
                    self.works();
                }
                self.asks.wrote(update);
            }
            "tool_call_update" => {
                let status = update["status"].as_str().unwrap_or_default();
                self.asks.went_on(&mut self.desk, call, status);
                if !child && matches!(status, "completed" | "failed") {
                    self.boundary();
                }
            }
            "usage_update" => {
                // None of a turn's yet: agy says it as it opens a conversation.
                if let Some(used) = update["used"].as_u64().filter(|used| *used > 0) {
                    let window = update["size"].as_u64();
                    if self.turns.compacts() {
                        // What the summary took, not what is left after it.
                        return true;
                    }
                    self.desk.snapshot().usage = Some(Usage {
                        limits: Vec::new(),
                        cost_usd: None,
                        context: Some(ContextUse { used, window }),
                    });
                    self.boundary();
                }
            }
            "available_commands_update" => self.takes(&update["availableCommands"]),
            "config_option_update" => {
                let options = &update["configOptions"];
                self.choices.updated(&mut self.desk, options);
            }
            "session_info_update" => {
                let title = update["title"].as_str().map(str::trim);
                if let Some(title) = title.filter(|title| !title.is_empty()) {
                    self.desk.snapshot().title = Some(Some(title.to_owned()));
                }
            }
            _ => {}
        }
        true
    }

    fn wrote(&mut self, kind: &str, update: &Value) -> bool {
        let text = update["content"]["text"].as_str().unwrap_or_default();
        let Some(step) = live::step(&update["messageId"]) else {
            return false;
        };
        let message = kind == "agent_message_chunk";
        if let Some(said) = live::notice(text).filter(|_| message) {
            self.turns.works(&mut self.desk);
            if !faults::warns(said) {
                self.fault = Some(said.to_owned());
            }
            return true;
        }
        let (was, unheard) = (self.desk.running, self.turns.unread().len());
        if self.work.stepped(step) {
            self.works();
        }
        if message {
            self.live.wrote(&mut self.desk, step, text);
        }
        !was || unheard != self.turns.unread().len()
    }

    /// The commands agy takes, which the apps list.
    fn takes(&mut self, commands: &Value) {
        let commands = commands.as_array().into_iter().flatten();
        let commands = commands.filter_map(|command| {
            let name = command["name"].as_str().filter(|name| valid_name(name))?;
            let said = command["description"].as_str().unwrap_or_default();
            let builtin = turns::COMMANDS.contains(&name);
            Some(Reported {
                name: name.to_owned(),
                description: said.chars().take(MAX_DESCRIPTION_CHARS).collect(),
                source: if builtin { "builtin" } else { "user" }.to_owned(),
            })
        });
        let commands: Vec<_> = commands.take(MAX_COMMANDS).collect();
        self.turns
            .takes(commands.iter().map(|one| one.name.clone()).collect());
        self.desk.host.commands = Some(commands);
    }

    /// The state the record tells, from what the parts know.
    fn settle(&mut self) {
        let desk = &mut self.desk;
        self.asks.show(desk, &self.work);
        self.work.settle(desk);
        let retries = self.again.due().is_some();
        let (running, open) = (desk.running || retries, self.phase == Phase::Open);
        let compacting = desk.running && self.turns.compacts();
        let snapshot = desk.snapshot();
        snapshot.compacting = compacting;
        snapshot.goes_on = self.work.goes_on() || self.turns.holds() || retries;
        snapshot.state = if !snapshot.approvals.is_empty() {
            State::Approval
        } else if self.asks.questions() {
            State::Input
        } else if !open || self.joining {
            State::Unknown
        } else if running {
            State::Running
        } else {
            State::Idle
        };
    }
}

impl Speaker for Keeper {
    type Harness = Own;
    type Launch = start::Launch;
    type Before = u64;
    const ID: &str = "agy";
    const NAME: &str = "Antigravity";

    fn is_program(name: &str, arguments: &[u8]) -> bool {
        start::is_agy(name, arguments, true)
    }
    fn alone(session: &str) -> Result<()> {
        start::alone(session)
    }
    fn before(session: &str) -> u64 {
        Tail::end(session)
    }
    /// The instructions come to the agent through the hooks, which run here too.
    fn started(
        host: Host<Own>,
        before: u64,
        launch: &start::Launch,
        _instructions: &str,
    ) -> Result<Self> {
        let mut keeper = Self::new(host, before);
        keeper.session = launch.session.clone();
        keeper.wanted = [&launch.model, &launch.effort, &launch.mode].map(Clone::clone);
        Ok(keeper)
    }
    fn taken_over(host: Host<Own>, _before: u64, noted: &Value) -> Result<Self> {
        let mut keeper = Self::new(host, 0);
        keeper.joining = true;
        let desk = &mut keeper.desk;
        let session = desk.host.identity.session_id.clone();
        keeper.tail = Tail::of(&session, noted["tail"].as_u64().unwrap_or_default());
        desk.running = noted["running"] == true;
        let turn = desk.host.observed.as_ref().and_then(|was| was.turn.clone());
        let snapshot = desk.snapshot();
        snapshot.turn = turn;
        snapshot.turn_error = noted["error"].as_str().map(str::to_owned);
        let limit = noted["limit"].as_str().map(str::to_owned);
        let limit = limit.map(|message| Hit { message });
        snapshot.limit.clone_from(&limit);
        snapshot.title = serde_json::from_value(noted["title"].clone()).unwrap_or_default();
        desk.host.limit_resets = limit.map(|hit| (hit, noted["resets"].as_i64()));
        desk.host.commands = serde_json::from_value(noted["commands"].clone()).unwrap_or_default();
        keeper.choices.restore(desk, &noted["choices"]);
        keeper.turns.restore(desk, &noted["turns"]);
        keeper.work.restore(&noted["work"]);
        keeper.asks.restore(&noted["asks"], &keeper.tail);
        if keeper.desk.running {
            keeper.live.joined();
        }
        Ok(keeper)
    }
    fn desk(&self) -> &Desk {
        &self.desk
    }
    fn desk_mut(&mut self) -> &mut Desk {
        &mut self.desk
    }
    fn opened(&self) -> bool {
        self.phase == Phase::Open
    }
    fn joining(&self) -> bool {
        self.joining
    }
    fn unfit(&mut self) -> Option<String> {
        self.unfit.take()
    }
    /// A line of agy's. One nobody here knows is passed over. Whether more than the text of a reply
    /// changed.
    fn heard(&mut self, line: &Value) -> bool {
        self.turns.sign();
        let update = &line["params"]["update"];
        let words = update["sessionUpdate"] == "agent_message_chunk";
        let more = !words && self.follow();
        let changed = match (line["method"].as_str(), line["id"].is_null()) {
            (Some("session/update"), _) => {
                let ours = line["params"]["sessionId"] == *self.desk.host.identity.session_id;
                ours && self.update(update)
            }
            (Some("session/request_permission"), false) => {
                self.asks.permission(&mut self.desk, line);
                true
            }
            (Some("elicitation/create"), false) => {
                self.asks.form(&mut self.desk, line);
                true
            }
            (Some(_), false) => {
                self.desk
                    .out
                    .push(json!({"jsonrpc": "2.0", "id": line["id"],
                    "error": {"code": -32601, "message": "Vendetta does not answer this"}}));
                false
            }
            (Some(_), true) => false,
            (None, _) => {
                self.answered(line["id"].as_str().unwrap_or_default(), line);
                true
            }
        };
        if changed || more {
            self.settle();
        }
        changed || more
    }
    /// A command of the worker's, checked by [`Host::operation`].
    fn asked(&mut self, command: &Value) {
        self.follow();
        let desk = &mut self.desk;
        let op = command["op"].as_str().unwrap_or_default();
        let retries = self.again.due().is_some();
        if op == "interrupt" && self.turns.is_other(command, desk.running || retries) {
            return desk.host.finish(Settlement::OtherTurn, None, None);
        }
        if matches!(op, "submit" | "interrupt") {
            self.again.over();
        }
        match op {
            "submit" => {
                let was = desk.running;
                self.turns.submit(desk, &mut self.choices, command);
                if !was && self.desk.running {
                    self.begins();
                }
            }
            "interrupt" if !desk.running && retries && command["held"] != true => {
                desk.host.finish(Settlement::Accepted, None, None);
            }
            "interrupt" => {
                if self.turns.interrupt(desk, command) {
                    self.asks.stopped(desk);
                }
            }
            "approve" => {
                if let Some(words) = self.asks.approve(desk, &self.work, command)
                    && self.turns.say(desk, &words).is_ok()
                {
                    self.begins();
                }
            }
            "withdraw" => self.turns.withdraw(desk, command),
            "answer" => self.asks.answer(desk, command),
            _ => desk.refuse("An agent without a terminal can't do this yet."),
        }
        self.settle();
    }
    fn overdue(&mut self) -> bool {
        self.turns.overdue(&mut self.desk)
    }
    fn noted(&self) -> Value {
        let snapshot = self.desk.host.snapshot.as_ref();
        // The next keeper does not go on with the turn: it failed.
        let cut_off = self.again.due().and(self.cut_off.as_ref());
        let error = snapshot.and_then(|now| now.turn_error.as_ref());
        json!({
            "tail": self.tail.at,
            "running": self.desk.running,
            "error": error.or(cut_off),
            "limit": snapshot.and_then(|now| now.limit.as_ref()).map(|hit| &hit.message),
            "resets": self.desk.host.limit_resets.as_ref().and_then(|(_, at)| *at),
            "title": snapshot.and_then(|now| now.title.clone()).flatten().map(Some),
            "commands": self.desk.host.commands,
            "choices": self.choices.noted(),
            "turns": self.turns.noted(),
            "work": self.work.noted(),
            "asks": self.asks.noted(),
        })
    }
    fn unread(&self) -> Vec<String> {
        self.turns.unread()
    }
    fn settle(&mut self) {
        self.settle();
    }
    /// It may have written a message down, or the last of its reply, and ended before its next line.
    fn gone(&mut self) {
        self.follow();
        // The answer its prompt still waits for comes no more.
        if self.fault.is_none() && self.work.finished() && self.turns.rowed() {
            self.desk.running = false;
        }
    }
    fn rests(&self) -> bool {
        !self.desk.running
            && !self.asks.waits()
            && !self.choices.waits()
            && self.turns.rests()
            && self.again.due().is_none()
            && self.live.due().is_none()
    }
    fn tick(&mut self, now: Instant) -> Result<bool> {
        if self.phase != Phase::Open {
            return Ok(false);
        }
        let mut changed = self.follow();
        changed |= self.work.tick(&self.desk, self.tail.data().as_deref(), now);
        self.live.tick(&mut self.desk, now);
        if let Some(end) = self.turns.tick(&mut self.desk, now, self.work.finished()) {
            self.ended(end);
            changed = true;
        }
        let ready = !self.desk.running
            && !self.asks.waits()
            && !self.choices.waits()
            && self.turns.unread().is_empty();
        if let Some(goes_on) = self.again.tick(now, ready) {
            if goes_on && self.turns.say(&mut self.desk, CONTINUE).is_ok() {
                self.begins();
            } else {
                self.again.over();
                self.desk.snapshot().turn_error = self.cut_off.take();
            }
            changed = true;
        }
        if changed {
            self.settle();
        }
        Ok(changed)
    }
    fn due(&self) -> Option<Instant> {
        let due = [
            self.live.due(),
            self.turns.due(),
            self.work.due(),
            self.again.due(),
        ];
        due.into_iter().flatten().min()
    }
}
