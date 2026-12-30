//! `vendetta-harness-claude keep -- COMMAND…`: starts the user's own `claude -p` with no terminal
//! and holds its conversation: the record and private socket a Mod's helper keeps ([`Host`]),
//! told from the lines Claude writes. Claude itself holds both pipes open too, so it outlives its
//! keeper. Each line from Claude goes through [`Keeper::heard`] to every part, and each command of
//! the worker's through [`Keeper::asked`] to the one that carries it out.
//!
//! A keeper may end at any moment, and another takes over its Claude ([`Keeper::over`]). Each part
//! has three functions for that: `noted` gives what Claude would not say again, kept in a file
//! before anything goes to Claude (ids and states, never anyone's words); `restore` takes it back
//! before the first line is heard; `rejoined` gets Claude's answer to the first request, which
//! names its state, its commands and its work. What Claude still waits on is asked again after
//! that, through [`Keeper::requested`], as if it had just come.

mod adopt;
mod asks;
mod forms;
mod hooks;
mod live;
mod pipes;
mod start;
#[cfg(test)]
mod tests;
mod turns;
mod work;

use super::host::Host;
use super::transport::Socket;
use super::wire::{Identity, Settlement, Snapshot};
use super::{Executable, ID, earlier, is_claude, nonce, private_dir, prune};
use anyhow::{Result, bail, ensure};
use pipes::Pipes;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::Write;
use std::process::Child;
use std::time::{Duration, Instant};
use vendetta_harness::native;
use vendetta_protocol::State;

/// How often the record's heartbeat is renewed and Claude looked after.
const TICK: Duration = Duration::from_secs(1);
/// How long a start waits for Claude's first answer before it is told as started all the same.
const FIRST_ANSWER: Duration = Duration::from_secs(10);
/// How long the program started may take to become Claude, past a wrapper of the user's.
const BECOMES: Duration = Duration::from_secs(5);

/// What every part works with.
struct Desk {
    /// The record and the socket; its snapshot is what the worker reads.
    host: Host,
    /// The lines on their way to Claude.
    out: Vec<Value>,
    /// Whether Claude said it is at work on a turn.
    running: bool,
}

impl Desk {
    fn snapshot(&mut self) -> &mut Snapshot {
        self.host.snapshot.get_or_insert_default()
    }
    /// Asks Claude `request`: the id its [`answer`] comes under.
    fn ask(&mut self, request: Value) -> Result<String> {
        let id = nonce()?;
        self.out
            .push(json!({"type": "control_request", "request_id": id, "request": request}));
        Ok(id)
    }
    /// Answers what Claude asked under `request_id`.
    fn reply(&mut self, request_id: &str, response: Value) {
        self.out
            .push(json!({"type": "control_response", "response": {
            "subtype": "success", "request_id": request_id, "response": response}}));
    }
    /// Whether nothing is on its way to Claude or the worker.
    fn rests(&self) -> bool {
        self.out.is_empty() && self.host.pending.is_none()
    }
    /// Tells the worker that its command was not carried out, and why in a sentence for the owner.
    fn refuse(&mut self, why: &str) {
        self.host
            .finish(Settlement::Rejected, None, Some(why.to_owned()));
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

struct Keeper {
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
        let mut desk = Desk {
            host,
            out: Vec::new(),
            running: false,
        };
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
        let changed = self.work.tick(&mut self.desk, now, ready);
        if changed {
            self.settle();
        }
        changed
    }

    /// The state the record tells, from what the parts know.
    fn settle(&mut self) {
        let desk = &mut self.desk;
        self.work.settle(desk);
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

    /// Hands on what the worker's socket took, and gives up what waited too long. Returns whether
    /// a command changed the keeper's state.
    fn serve(&mut self, socket: &Socket) -> Result<bool> {
        let mut changed = false;
        loop {
            if let Some(command) = self.desk.host.pending.as_mut().and_then(|pending| {
                pending.dispatched |= pending.command.is_some();
                pending.command.take()
            }) {
                self.asked(&command);
                changed = true;
            }
            match socket.listener.accept() {
                Ok((stream, _)) => {
                    let _ = self.desk.host.external(stream);
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error.into()),
            }
        }
        let waited = |pending: &super::wire::Pending| Instant::now() >= pending.deadline;
        if self.desk.host.pending.as_ref().is_some_and(waited) {
            if !self.turns.overdue(&mut self.desk) {
                self.desk.host.expire();
            }
            changed = true;
        }
        self.desk.host.settle_switch()?;
        Ok(changed)
    }
}

/// Runs as the next keeper of the Claude `pid`: nothing is told, as nobody waits for it.
fn adopt(pid: u32) -> Result<()> {
    let (mut held, noted) = adopt::take(pid)?;
    let before = turns::earlier(&noted.session);
    keep(
        &noted.session.clone(),
        before,
        Some(&noted.parts),
        None,
        None,
        &mut held,
    )
}

/// Records why the Claude `pid` has lost its keeper.
fn not_kept(pid: u32, error: &anyhow::Error) {
    let state = vendetta_protocol_rt::state_directory();
    native::record_failure(&state, ID, &format!("Keeper of {pid}: {error:#}"));
}

/// The most workflow text accepted on stdin at launch (1 MiB, matching the Mod).
const MAX_INSTRUCTIONS: u64 = 1024 * 1024;

/// Runs as the keeper of a new Claude: one line on stdout says it runs, `{pid, start}`; an error
/// before that says why none does, and none runs then.
pub(crate) fn run(arguments: &[String]) -> Result<()> {
    // A session of its own: what ends the worker's does not end this.
    // SAFETY: takes nothing and changes only this process.
    ensure!(
        unsafe { libc::setsid() } != -1,
        "The keeper has no session of its own"
    );
    if let [flag, pid] = arguments
        && flag == "--adopt"
    {
        // Nobody reads what it says.
        let pid = pid.parse()?;
        return adopt(pid).inspect_err(|error| not_kept(pid, error));
    }
    if let [flag, command @ ..] = arguments
        && flag == "--check"
    {
        return start::Launch::read(command)?.check();
    }
    let (workflows, arguments) = match arguments {
        [flag, rest @ ..] if flag == "--instructions-stdin" => {
            use std::io::Read;
            use std::os::fd::AsRawFd;
            let mut text = String::new();
            std::io::stdin()
                .take(MAX_INSTRUCTIONS)
                .read_to_string(&mut text)?;
            // Point fd 0 at /dev/null now that instructions have been read.
            if let Ok(nothing) = std::fs::File::open("/dev/null") {
                // SAFETY: fd 0 is an open descriptor of this process.
                unsafe { libc::dup2(nothing.as_raw_fd(), 0) };
            }
            (text, rest)
        }
        rest => (String::new(), rest),
    };
    let launch = start::Launch::read(arguments)?;
    adopt::alone(&launch.session)?;
    let before = match launch.resumed {
        true => turns::earlier(&launch.session),
        false => Default::default(),
    };
    let pipes = Pipes::make(&native::keep_directory(), &nonce()?)?;
    let (claude, errors) = match launch.start(&pipes) {
        Ok(started) => started,
        Err(error) => {
            pipes.remove();
            return Err(error);
        }
    };
    let mut held = Held::started(claude, pipes);
    held.errors = Some(errors);
    let kept = keep(
        &launch.session,
        before,
        None,
        Some(&workflows),
        launch.name.clone(),
        &mut held,
    );
    let ended = !held.told && !held.runs();
    let errors = held.errors.take();
    if let (Err(error), true) = (&kept, held.told) {
        // Nobody reads what it says any more.
        not_kept(held.pid, error);
    }
    // Before the error is told: with it, nothing runs.
    drop(held);
    match kept {
        Err(error) if ended => {
            bail!(
                "{}",
                errors
                    .and_then(start::why_it_ended)
                    .unwrap_or(format!("{error:#}"))
            )
        }
        kept => kept,
    }
}

/// A Claude and its pipes. Its end alone decides what becomes of them, however the keeper stops:
/// one nobody was told of is ended, and one that is known goes on, with its pipes and what is
/// noted of it, which the worker looks after then.
struct Held {
    /// None of one another keeper started.
    child: Option<Child>,
    pid: u32,
    start: String,
    pipes: Pipes,
    /// Whoever started this knows that it runs.
    told: bool,
    /// What Claude writes to stderr, for whoever starts it, until they know that it runs.
    errors: Option<std::fs::File>,
    /// Claude may have half a line, which the next one ends it with.
    half: bool,
    /// As last written.
    noted: Vec<u8>,
}

impl Held {
    fn started(claude: Child, pipes: Pipes) -> Self {
        Self {
            pid: claude.id(),
            start: vendetta_protocol_rt::process::process_start(claude.id()),
            child: Some(claude),
            told: false,
            errors: None,
            half: false,
            noted: Vec::new(),
            pipes,
        }
    }
    fn runs(&mut self) -> bool {
        match &mut self.child {
            Some(child) => !matches!(child.try_wait(), Ok(Some(_))),
            None => {
                vendetta_protocol_rt::process::process_start(self.pid) == self.start
                    && !vendetta_protocol_rt::process::zombie(self.pid)
            }
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if !self.told && self.runs() {
            // With what it started, such as Claude itself under a wrapper: it leads its group.
            // SAFETY: its own child, not reaped yet, so the group is still its.
            unsafe { libc::kill(-(self.pid as libc::pid_t), libc::SIGKILL) };
            let _ = self.child.as_mut().map(Child::wait);
        }
        if !self.told && !self.runs() {
            self.pipes.remove();
        }
    }
}

/// Keeps the Claude `held` until it ends, or a newer build of this program is to; `noted` by the
/// keeper before, if there was one.
fn keep(
    session: &str,
    before: HashSet<u128>,
    noted: Option<&Value>,
    workflows: Option<&str>,
    initial_name: Option<String>,
    held: &mut Held,
) -> Result<()> {
    let (root, start) = (held.pid, held.start.clone());
    let executable = Executable::current()?;
    let becomes = Instant::now() + BECOMES;
    while native::verify_root(root, &start, is_claude).is_err() {
        ensure!(held.runs(), "Claude ended as it started");
        ensure!(
            Instant::now() < becomes,
            "The program configured for Claude starts it as another process, which can't run without a terminal yet"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let directory = native::directory()?;
    private_dir(&directory)?;
    let records = vendetta_protocol_rt::records_directory();
    let helper_start = vendetta_protocol_rt::process::process_start(std::process::id());
    ensure!(!helper_start.is_empty(), "Missing helper lifetime");
    let socket = Socket::bind(
        directory.join(format!("{ID}-{root}-{start}.sock")),
        root,
        &start,
        &helper_start,
    )?;
    let record = records.join(format!(
        "{}{}-{helper_start}.json",
        native::record_prefix(ID, root, &start),
        std::process::id()
    ));
    let prior = earlier(&records, root, &start, &record);
    let identity = Identity {
        provider: ID.to_string(),
        pid: root,
        process_start: start.clone(),
        session_id: session.to_owned(),
    };
    let mut host = Host::new(identity, record, &prior)?;
    host.headless = true;
    let mut keeper = match noted {
        Some(noted) => Keeper::over(host, before, noted)?,
        None => Keeper::new(host, before, workflows, initial_name)?,
    };
    let mut prior = Some(prior);
    let first_answer = Instant::now() + FIRST_ANSWER;
    let mut tick = Instant::now();
    loop {
        let ended = !held.runs();
        let mut changed = false;
        for line in held.pipes.read()? {
            changed |= keeper.heard(&line);
        }
        if ended {
            held.note(&keeper)?;
            keeper.desk.host.invalidate();
            let _ = keeper.desk.host.persist();
            ensure!(held.told, "Claude ended as it started");
            return Ok(());
        }
        // Told already, it stays and takes no message.
        if let Some(why) = keeper.unfit.take().filter(|_| !held.told) {
            bail!(why);
        }
        changed |= keeper.hooks.drain(&mut keeper.desk);
        changed |= keeper.serve(&socket)?;
        let now = Instant::now();
        changed |= keeper.tick(now);
        keeper.desk.host.serve_reads(now);
        let mut beat = false;
        if now >= tick {
            tick = now + TICK;
            beat = true;
            if !vendetta_protocol_rt::process::suspended(root) {
                keeper.desk.host.healthy = Some(now);
            }
            if keeper.desk.host.judge_servers(now) {
                keeper.settle();
            }
            let rests = held.pipes.rests()
                && keeper.desk.rests()
                && keeper.opening.is_none()
                && keeper.hooks.rests()
                && keeper.work.rests();
            if held.told && rests && executable.replaced() {
                // The worker starts the next one; what was last told stands meanwhile.
                held.note(&keeper)?;
                return keeper.desk.host.write(true);
            }
        }
        // What the keeper before told stands until Claude answered this one.
        if (changed || beat || keeper.desk.host.written.is_none())
            && (!keeper.joining || now >= first_answer)
        {
            keeper.desk.host.persist()?;
            if let Some(prior) = prior.take() {
                prune(&prior);
            }
        }
        let outgoing = !keeper.desk.out.is_empty();
        for line in keeper.desk.out.drain(..) {
            held.pipes.say(&line)?;
        }
        if changed || outgoing || held.half || held.noted.is_empty() {
            // Noted before Claude gets it. One it answered had no half line.
            held.half = held.pipes.may_break() || held.half && keeper.opening.is_some();
            held.note(&keeper)?;
        }
        held.pipes.flush()?;
        if !held.told && (keeper.opening.is_none() || now >= first_answer) {
            let mut starter = std::io::stdout();
            writeln!(starter, "{}", json!({"pid": root, "start": start}))?;
            starter.flush()?;
            held.told = true;
            held.errors = None;
            start::let_go()?;
        }
        let mut deadline = tick;
        if let Some(pending) = &keeper.desk.host.pending {
            deadline = deadline.min(pending.deadline);
        }
        if let Some(due) = keeper.desk.host.reads.due() {
            deadline = deadline.min(due);
        }
        if let Some(due) = keeper.work.continue_due() {
            deadline = deadline.min(due);
        }
        held.pipes
            .wait(&socket.listener, keeper.hooks.wake_fd(), deadline)?;
    }
}
