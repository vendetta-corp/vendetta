//! `vendetta-harness-claude keep -- COMMAND…`: starts the user's own `claude -p` with no terminal
//! and holds its conversation: the record and private socket a Mod's helper keeps ([`Host`]),
//! told from the lines Claude writes. Claude itself holds both pipes open too, so it outlives its
//! keeper. Each line from Claude goes through [`Keeper::heard`] to every part, and each command of
//! the worker's through [`Keeper::asked`] to the one that carries it out.

mod adopt;
mod asks;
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
use super::{ID, earlier, is_claude, nonce, private_dir, prune};
use anyhow::{Result, bail, ensure};
use pipes::Pipes;
use serde_json::{Value, json};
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
    /// Why this Claude cannot be kept, once known.
    unfit: Option<String>,
    asks: asks::Asks,
    turns: turns::Turns,
    work: work::Work,
    hooks: hooks::Hooks,
    live: live::Live,
}

impl Keeper {
    /// `resumed`: the conversation began in an earlier process.
    fn new(host: Host, resumed: bool) -> Result<Self> {
        let mut desk = Desk {
            host,
            out: Vec::new(),
            running: false,
        };
        let opening = Some(desk.ask(json!({"subtype": "initialize"}))?);
        Ok(Self {
            desk,
            opening,
            unfit: None,
            asks: Default::default(),
            turns: turns::Turns::new(resumed),
            work: Default::default(),
            hooks: Default::default(),
            live: Default::default(),
        })
    }

    /// A line from Claude. One nobody here knows is passed over.
    fn heard(&mut self, line: &Value) {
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
                    self.turns.opened(response);
                }
                Err(why) => self.unfit = Some(why),
            }
        }
        self.asks.heard(desk, line);
        self.turns.heard(desk, line);
        self.work.heard(desk, line);
        self.hooks.heard(desk, line);
        self.live.heard(desk, line);
        if line["type"] == "control_request" {
            self.requested(line);
        }
        self.settle();
    }

    /// Something Claude asks its host, which waits for the answer.
    fn requested(&mut self, line: &Value) {
        let (id, request) = (&line["request_id"], &line["request"]);
        let Some(id) = id.as_str() else { return };
        match request["subtype"].as_str().unwrap_or_default() {
            "can_use_tool" => self.asks.tool(&mut self.desk, id, request),
            "elicitation" => self.asks.form(&mut self.desk, id),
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
        match command["op"].as_str().unwrap_or_default() {
            "submit" => self.turns.submit(desk, command),
            "interrupt" if command["held"] != true => self.turns.interrupt(desk),
            "interrupt" => desk.refuse(
                "An agent without a terminal has no Send now yet. The message goes with its turn.",
            ),
            "approve" => self.asks.approve(desk, command),
            // The worker says it is already with the agent, as it is.
            "withdraw" => desk.host.finish(Settlement::Rejected, None, None),
            _ => desk.refuse("An agent without a terminal can't do this yet."),
        }
        self.settle();
    }

    /// The state the record tells, from what the parts know.
    fn settle(&mut self) {
        let desk = &mut self.desk;
        let (running, open) = (desk.running, self.opening.is_some());
        let snapshot = desk.snapshot();
        snapshot.state = if !snapshot.approvals.is_empty() {
            State::Approval
        } else if open {
            State::Unknown
        } else if running {
            State::Running
        } else {
            State::Idle
        };
    }

    /// Hands on what the worker's socket took, and gives up what waited too long.
    fn serve(&mut self, socket: &Socket) -> Result<()> {
        loop {
            if let Some(command) = self.desk.host.pending.as_mut().and_then(|pending| {
                pending.dispatched |= pending.command.is_some();
                pending.command.take()
            }) {
                self.asked(&command);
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
            self.desk.host.expire();
        }
        Ok(())
    }
}

/// Runs as the keeper of a new Claude: one line on stdout says it runs, `{pid, start}`; an error
/// before that says why none does.
pub(crate) fn run(arguments: &[String]) -> Result<()> {
    // A session of its own: what ends the worker's does not end this.
    // SAFETY: takes nothing and changes only this process.
    ensure!(
        unsafe { libc::setsid() } != -1,
        "The keeper has no session of its own"
    );
    let launch = start::Launch::read(arguments)?;
    adopt::alone(&launch.session)?;
    let mut pipes = Pipes::make(&nonce()?)?;
    let (mut claude, errors) = launch.start(&pipes)?;
    let started = keep(&launch, &mut pipes, &mut claude);
    pipes.remove();
    match started {
        Err(error) if matches!(claude.try_wait(), Ok(Some(_))) => {
            bail!(
                "{}",
                start::why_it_ended(errors).unwrap_or(format!("{error:#}"))
            )
        }
        ended => ended,
    }
}

fn keep(launch: &start::Launch, pipes: &mut Pipes, claude: &mut Child) -> Result<()> {
    let root = claude.id();
    let start = vendetta_protocol_rt::process::process_start(root);
    let becomes = Instant::now() + BECOMES;
    while native::verify_root(root, &start, is_claude).is_err() {
        ensure!(claude.try_wait()?.is_none(), "Claude ended as it started");
        if Instant::now() >= becomes {
            let _ = claude.kill();
            let _ = claude.wait();
            bail!(
                "The program configured for Claude starts it as another process, which can't run without a terminal yet"
            );
        }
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
        session_id: launch.session.clone(),
    };
    let mut host = Host::new(identity, record, &prior);
    host.headless = true;
    prune(&prior);
    let mut keeper = Keeper::new(host, launch.resumed)?;
    let mut told = false;
    let first_answer = Instant::now() + FIRST_ANSWER;
    let mut tick = Instant::now();
    loop {
        let ended = claude.try_wait()?.is_some();
        for line in pipes.read()? {
            keeper.heard(&line);
        }
        if ended {
            keeper.desk.host.invalidate();
            let _ = keeper.desk.host.persist();
            ensure!(told, "Claude ended as it started");
            return Ok(());
        }
        if let Some(why) = keeper.unfit.take() {
            let _ = claude.kill();
            let _ = claude.wait();
            // The reason, not that it ended.
            println!("{}", json!({ "error": why }));
            return Ok(());
        }
        keeper.serve(&socket)?;
        if Instant::now() >= tick {
            tick = Instant::now() + TICK;
            if !vendetta_protocol_rt::process::suspended(root) {
                keeper.desk.host.healthy = Some(Instant::now());
            }
            keeper.desk.host.judge_servers(Instant::now());
        }
        keeper.desk.host.persist()?;
        for line in keeper.desk.out.drain(..) {
            pipes.say(&line)?;
        }
        pipes.flush()?;
        if !told && (keeper.opening.is_none() || Instant::now() >= first_answer) {
            told = true;
            println!("{}", json!({"pid": root, "start": start}));
            std::io::stdout().flush()?;
            start::let_go()?;
        }
        let deadline = keeper.desk.host.pending.as_ref().map(|p| p.deadline);
        pipes.wait(&socket.listener, deadline.map_or(tick, |at| at.min(tick)))?;
    }
}
