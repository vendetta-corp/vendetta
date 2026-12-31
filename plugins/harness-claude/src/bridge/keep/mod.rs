//! A Claude without a terminal, `claude -p` on stream-json, as [`vendetta_keeper::keep`] keeps it.
//! Each line from Claude goes through [`Keeper::heard`] to every part, and each command of the
//! worker's through [`Keeper::asked`] to the one that carries it out.
//!
//! Another keeper may take over ([`Keeper::over`]). Each part has three functions for that: `noted`
//! gives what Claude would not say again; `restore` takes it back before the first line is heard;
//! `rejoined` gets Claude's answer to the first request, which names its state, its commands and
//! its work. What Claude still waits on is asked again after that, through [`Keeper::requested`],
//! as if it had just come.

mod asks;
mod forms;
mod hooks;
mod live;
mod removals;
mod start;
#[cfg(test)]
mod tests;
mod turns;
mod work;

use super::side::{Host, Side, Told};
use super::{ID, is_claude};
use anyhow::Result;
use serde_json::{Value, json};
use std::{collections::HashSet, os::fd::RawFd, time::Instant};
use vendetta_keeper::keep::Speaker;
use vendetta_keeper::nonce;
use vendetta_keeper::wire::Settlement;
use vendetta_protocol::State;

/// What every part works with.
type Desk = vendetta_keeper::keep::Desk<Side>;

/// The two ways a line of ours is more than a message.
trait Talk {
    /// Asks Claude `request`: the id its [`answer`] comes under.
    fn ask(&mut self, request: Value) -> Result<String>;
    /// Answers what Claude asked under `request_id`.
    fn reply(&mut self, request_id: &str, response: Value);
}

impl Talk for Desk {
    fn ask(&mut self, request: Value) -> Result<String> {
        let id = nonce()?;
        self.out
            .push(json!({"type": "control_request", "request_id": id, "request": request}));
        Ok(id)
    }
    fn reply(&mut self, request_id: &str, response: Value) {
        self.out
            .push(json!({"type": "control_response", "response": {
            "subtype": "success", "request_id": request_id, "response": response}}));
    }
}

/// Claude's answer in `line` to what was asked under `id`: none for any other line.
fn answer<'a>(line: &'a Value, id: Option<&str>) -> Option<Result<&'a Value, &'a str>> {
    let response = &line["response"];
    if line["type"] != "control_response" || response["request_id"].as_str() != Some(id?) {
        return None;
    }
    Some(match response["subtype"] == "success" {
        true => Ok(&response["response"]),
        false => Err(response["error"].as_str().unwrap_or("Claude refused it")),
    })
}

pub(super) struct Keeper {
    desk: Desk,
    /// The first request, until Claude answers it.
    opening: Option<String>,
    /// Claude ran before this keeper, which has not heard from it yet.
    joining: bool,
    /// Why this Claude cannot be kept, once known.
    unfit: Option<String>,
    asks: asks::Asked,
    turns: turns::Turns,
    work: work::Work,
    hooks: hooks::Hooks,
    live: live::Live,
}

impl Keeper {
    /// `before`: the ids the conversation has from before this process.
    /// `workflows`: the workflows text for this session at start (`None` on rejoin).
    /// `initial_name`: `--name` for a new conversation (`None` on resume/rejoin).
    fn new(
        host: Host,
        before: HashSet<u128>,
        workflows: Option<&str>,
        initial_name: Option<String>,
    ) -> Result<Self> {
        let mut desk = Desk::new(host);
        // One with nothing in it yet, so that nothing is supposed of it.
        desk.snapshot().live = true;
        if let Some(title) = &initial_name {
            desk.snapshot().title = Some(Some(title.clone()));
        }
        let opening = Some(desk.ask(hooks::initialize(workflows))?);
        Ok(Self {
            desk,
            opening,
            joining: false,
            unfit: None,
            asks: Default::default(),
            turns: turns::Turns::new(before, initial_name),
            work: Default::default(),
            hooks: hooks::Hooks::new(workflows),
            live: Default::default(),
        })
    }

    /// The next keeper of a Claude that runs, by what the one before it `noted`.
    fn over(host: Host, before: HashSet<u128>, noted: &Value) -> Result<Self> {
        let mut keeper = Self::new(host, before, None, None)?;
        keeper.joining = true;
        let desk = &mut keeper.desk;
        keeper.asks.restore(&noted["asks"]);
        keeper.turns.restore(desk, &noted["turns"]);
        keeper.work.restore(desk, &noted["work"]);
        keeper.hooks.restore(desk, &noted["hooks"]);
        keeper.live.restore(desk, &noted["live"]);
        Ok(keeper)
    }

    /// What the next keeper gets.
    fn noted(&self) -> Value {
        json!({
            "asks": self.asks.noted(),
            "turns": self.turns.noted(),
            "work": self.work.noted(),
            "hooks": self.hooks.noted(),
            "live": self.live.noted(),
        })
    }

    /// Claude answered this keeper, its second or a later one, with `line`.
    fn rejoin(&mut self, line: &Value) {
        let (desk, claude) = (&mut self.desk, &line["response"]["response"]);
        desk.running = claude["session_state"] != "idle";
        if desk.running {
            let turn = desk.host.observed.as_ref().and_then(|was| was.turn.clone());
            let snapshot = desk.snapshot();
            snapshot.turn = snapshot.turn.take().or(turn);
        }
        self.asks.rejoined(desk, claude);
        self.turns.rejoined(desk, claude);
        self.work.rejoined(desk, claude);
        self.hooks.rejoined(desk, claude);
        self.live.rejoined(desk, claude);
        let open = line["response"]["pending_permission_requests"].as_array();
        for request in open.into_iter().flatten() {
            self.requested(request);
        }
    }

    /// A line from Claude. One nobody here knows is passed over. Returns whether the keeper's
    /// state or note may have changed (`stream_event` is live text in memory alone).
    fn heard(&mut self, line: &Value) -> bool {
        if line["type"] == "stream_event" {
            self.live.heard(&mut self.desk, line);
            return false;
        }
        let desk = &mut self.desk;
        if let Some(opened) = answer(line, self.opening.as_deref()) {
            self.opening = None;
            match opened
                .map_err(str::to_owned)
                .and_then(|response| start::fits(response).map(|()| response))
            {
                Ok(response) => {
                    let snapshot = desk.snapshot();
                    snapshot.keeps_ids = true;
                    snapshot.can_submit = true;
                    self.turns.opened(desk, response);
                    if std::mem::take(&mut self.joining) {
                        self.rejoin(line);
                    } else {
                        self.work.opened(desk, response);
                    }
                }
                Err(why) => self.unfit = Some(why),
            }
        }
        let desk = &mut self.desk;
        if let Some(command) = self.asks.heard(desk, line) {
            self.turns.planned(desk, &command);
        }
        if let Some(switch) = self.turns.heard(desk, line) {
            self.work.switched(desk, switch);
        }
        self.work.heard(desk, line);
        self.hooks.heard(desk, line);
        self.live.heard(desk, line);
        if line["type"] == "control_request" {
            self.requested(line);
        }
        self.settle();
        true
    }

    /// Something Claude asks its host, which waits for the answer.
    fn requested(&mut self, line: &Value) {
        let (id, request) = (&line["request_id"], &line["request"]);
        let Some(id) = id.as_str() else { return };
        match request["subtype"].as_str().unwrap_or_default() {
            "can_use_tool" => self.asks.tool(&mut self.desk, id, request),
            "elicitation" => self.asks.form(&mut self.desk, id, request),
            "hook_callback" => self.hooks.callback(&mut self.desk, id, request),
            other => self
                .desk
                .out
                .push(json!({"type": "control_response", "response": {
                    "subtype": "error", "request_id": id,
                    "error": format!("Vendetta does not answer {other}")}})),
        }
    }

    /// A command of the worker's, checked by [`Host::operation`].
    fn asked(&mut self, command: &Value) {
        let desk = &mut self.desk;
        let op = command["op"].as_str().unwrap_or_default();
        let waiting_retry = self.work.continue_due().is_some();
        if op == "interrupt" && self.turns.is_other(command, desk.running || waiting_retry) {
            return desk.host.finish(Settlement::OtherTurn, None, None);
        }
        if matches!(op, "submit" | "interrupt") {
            self.work.reset_continuation();
        }
        match op {
            "submit" if !self.turns.had(command) && self.asks.plans(desk, command) => {}
            "submit" => self.turns.submit(desk, command),
            "interrupt" if !desk.running && waiting_retry && command["held"] != true => {
                desk.host.finish(Settlement::Accepted, None, None);
            }
            "interrupt" => self.turns.interrupt(desk, command),
            "approve" => self.asks.approve(desk, command),
            "withdraw" => self.turns.withdraw(desk, command),
            "answer" => self.asks.answer(desk, command),
            _ => desk.refuse("An agent without a terminal can't do this yet."),
        }
        self.settle();
    }

    /// Runs timed keeper work (automatic continuation after a transient API error).
    fn tick(&mut self, now: Instant) -> bool {
        let ready = !self.desk.running
            && self.opening.is_none()
            && !self.asks.questions()
            && self.desk.snapshot().approvals.is_empty()
            && !self.desk.snapshot().compacting
            && self.turns.unread().is_empty();
        let changed =
            self.asks.tick(&mut self.desk, now) | self.work.tick(&mut self.desk, now, ready);
        if changed {
            self.settle();
        }
        changed
    }

    /// The state the record tells, from what the parts know.
    fn settle(&mut self) {
        let desk = &mut self.desk;
        self.work.settle(desk, self.asks.held());
        let (running, open) = (desk.running, self.opening.is_some());
        let asks = self.asks.questions();
        // One it has and has not begun starts a turn at any moment.
        let goes_on = self.work.goes_on(desk) || self.turns.waits();
        let waiting_retry = self.work.continue_due().is_some();
        let snapshot = desk.snapshot();
        snapshot.goes_on = goes_on;
        snapshot.state = if !snapshot.approvals.is_empty() {
            State::Approval
        } else if asks {
            State::Input
        } else if open {
            State::Unknown
        } else if running || waiting_retry {
            State::Running
        } else {
            State::Idle
        };
    }
}

impl Speaker for Keeper {
    type Harness = Side;
    type Launch = start::Launch;
    type Before = HashSet<u128>;
    const ID: &str = ID;
    const NAME: &str = "Claude";
    const PLACES: &[&str] = &["CLAUDE_CONFIG_DIR"];

    fn is_program(name: &str, args: &[u8]) -> bool {
        is_claude(name, args)
    }
    fn alone(session: &str) -> Result<()> {
        vendetta_harness_claude::open::alone(session)
    }
    fn before(session: &str) -> HashSet<u128> {
        turns::earlier(session)
    }
    fn started(
        host: Host,
        before: HashSet<u128>,
        launch: &start::Launch,
        instructions: &str,
    ) -> Result<Self> {
        let mut keeper = Self::new(host, before, Some(instructions), launch.name.clone())?;
        keeper.asks.removals(launch.removals_off);
        Ok(keeper)
    }
    fn taken_over(host: Host, before: HashSet<u128>, noted: &Value) -> Result<Self> {
        Self::over(host, before, noted)
    }
    fn desk(&self) -> &Desk {
        &self.desk
    }
    fn desk_mut(&mut self) -> &mut Desk {
        &mut self.desk
    }
    fn opened(&self) -> bool {
        self.opening.is_none()
    }
    fn joining(&self) -> bool {
        self.joining
    }
    fn unfit(&mut self) -> Option<String> {
        self.unfit.take()
    }
    fn heard(&mut self, line: &Value) -> bool {
        self.heard(line)
    }
    fn asked(&mut self, command: &Value) {
        self.asked(command);
    }
    fn overdue(&mut self) -> bool {
        self.turns.overdue(&mut self.desk)
    }
    fn noted(&self) -> Value {
        self.noted()
    }
    fn unread(&self) -> Vec<String> {
        self.turns.unread()
    }
    /// It may have ended between a turn's result and the line that says it rests.
    fn gone(&mut self) {
        if self.turns.done() && !self.work.goes_on(&self.desk) {
            self.desk.running = false;
        }
    }
    fn settle(&mut self) {
        self.settle();
    }
    fn rests(&self) -> bool {
        self.hooks.rests() && self.work.rests()
    }
    fn tick(&mut self, now: Instant) -> Result<bool> {
        self.desk.host.settle_switch()?;
        Ok(self.tick(now))
    }
    fn due(&self) -> Option<Instant> {
        self.work.continue_due()
    }
    fn drain(&mut self) -> bool {
        self.hooks.drain(&mut self.desk)
    }
    fn wake_fd(&self) -> Option<RawFd> {
        self.hooks.wake_fd()
    }
}
