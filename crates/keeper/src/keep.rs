//! `keep [--instructions-stdin] -- COMMAND…`, for any harness: starts a program with no terminal
//! and holds its conversation: its record and private socket ([`Host`]), told from the lines it
//! writes. The program itself holds both pipes open too, so it outlives its keeper. A line of its
//! own goes to [`Speaker::heard`], and a command of the worker's to [`Speaker::asked`].
//!
//! A keeper may end at any moment, and another takes over its program (`keep --adopt PID`) by what
//! [`Speaker::noted`] gave: kept in a file before anything goes to the program (ids and states,
//! never anyone's words).

use super::host::{Harness, Host};
use super::pipes::Pipes;
use super::start;
use super::transport::Socket;
use super::wire::{Identity, Settlement, Snapshot};
use super::{Executable, adopt, earlier, nonce, private_dir, prune};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::Write,
    os::fd::RawFd,
    process::{Child, Command},
    time::{Duration, Instant},
};
use vendetta_harness::native::{self, Delivery};

pub use start::launch;

/// How often the record's heartbeat is renewed and the program looked after.
const TICK: Duration = Duration::from_secs(1);
/// How long a start waits for the program's first answer before it is told as started all the same.
const FIRST_ANSWER: Duration = Duration::from_secs(10);
/// How long the program started may take to become the harness's, past a wrapper of the user's.
const BECOMES: Duration = Duration::from_secs(5);

/// What the keeper and the harness's speaker both work with.
pub struct Desk<H> {
    /// The record and the socket; its snapshot is what the worker reads.
    pub host: Host<H>,
    /// The lines on their way to the program.
    pub out: Vec<Value>,
    /// Whether the program said it is at work on a turn.
    pub running: bool,
}

impl<H: Harness> Desk<H> {
    pub fn new(host: Host<H>) -> Self {
        Self {
            host,
            out: Vec::new(),
            running: false,
        }
    }
    pub fn snapshot(&mut self) -> &mut Snapshot {
        self.host.snapshot.get_or_insert_default()
    }
    /// Whether nothing is on its way to the program or the worker.
    pub fn rests(&self) -> bool {
        self.out.is_empty() && self.host.pending.is_none()
    }
    /// Tells the worker that its command was not carried out, and why in a sentence for the owner.
    pub fn refuse(&mut self, why: &str) {
        self.host
            .finish(Settlement::Rejected, None, Some(why.to_owned()));
    }
    /// The id of the worker's command that waits for its answer.
    pub fn waiting(&self) -> Option<&str> {
        self.host.pending.as_ref().map(|pending| &*pending.id)
    }
    /// Settles the command `id`, if it still waits, by what became of its message.
    pub fn settles(&mut self, id: &str, fate: Delivery) {
        if self.waiting() == Some(id) {
            self.host.finish(Settlement::Accepted, Some(fate), None);
        }
    }
    /// Gives the command `id`, if it still waits, `time` from now.
    pub fn within(&mut self, id: &str, time: Duration) {
        if let Some(pending) = self.host.pending.as_mut().filter(|p| p.id == id) {
            pending.deadline = Instant::now() + time;
        }
    }
}

/// How a program is started, by the command the worker gives.
pub trait Launch: Sized {
    /// Of the user's `program` and its `arguments`, whose environment is this process's by now.
    fn read(program: &str, arguments: &[String]) -> Result<Self>;
    /// Refuses, before anything is stopped for it, what would not run.
    fn check(&self) -> Result<()>;
    /// The conversation it will have; empty while only the program can name a new one: the speaker
    /// then sets it in its [`Host::identity`] once told.
    fn session(&self) -> &str;
    /// It goes on with a conversation there is.
    fn resumed(&self) -> bool;
    /// The program with all it takes to talk in lines; the keeper gives it its input and output.
    fn command(&self) -> Command;
}

/// A harness's side of the talk with a program without a terminal: all that depends on its lines.
pub trait Speaker: Sized {
    type Harness: Harness;
    type Launch: Launch;
    /// What is read of a conversation before the program goes on with it.
    type Before: Default;
    /// The provider's id, and its name in a sentence.
    const ID: &str;
    const NAME: &str;
    /// The variables that say where the program keeps its files: a keeper that takes it over has
    /// them as the program does.
    const PLACES: &[&str] = &[];

    /// Whether process `name` with arguments `args` is the harness's program.
    fn is_program(name: &str, args: &[u8]) -> bool;
    /// Refuses while another program has the conversation `session`; empty for a new one that the
    /// program names itself.
    fn alone(session: &str) -> Result<()>;
    fn before(session: &str) -> Self::Before;
    /// Of a program just started: its first lines go to the desk. `instructions` came on stdin.
    fn started(
        host: Host<Self::Harness>,
        before: Self::Before,
        launch: &Self::Launch,
        instructions: &str,
    ) -> Result<Self>;
    /// Of a program that runs, by what the keeper before it `noted`; its first lines, too, are the
    /// harness's to choose.
    fn taken_over(host: Host<Self::Harness>, before: Self::Before, noted: &Value) -> Result<Self>;

    fn desk(&self) -> &Desk<Self::Harness>;
    fn desk_mut(&mut self) -> &mut Desk<Self::Harness>;
    /// Whether the program answered this keeper, so that it is known to run.
    fn opened(&self) -> bool;
    /// Whether what the record said before still stands, as the program has yet to tell this keeper.
    fn joining(&self) -> bool;
    /// Why this program cannot be kept, once known.
    fn unfit(&mut self) -> Option<String>;
    /// A line of the program's. Returns whether the state or what is noted may have changed.
    fn heard(&mut self, line: &Value) -> bool;
    /// A command of the worker's, checked by [`Host::operation`], to settle by [`Host::finish`].
    fn asked(&mut self, command: &Value);
    /// The time for a command is over. Whether that was dealt with: it expires else.
    fn overdue(&mut self) -> bool {
        false
    }
    /// What the next keeper gets: ids and states, never anyone's words.
    fn noted(&self) -> Value;
    /// The prompts the program has and has not begun.
    fn unread(&self) -> Vec<String>;
    /// Tells the record's state anew.
    fn settle(&mut self);
    /// The program ended: takes what it left and did not say, before the last is noted.
    fn gone(&mut self) {}
    /// Whether the harness has nothing under way that a next keeper would not know of.
    fn rests(&self) -> bool {
        true
    }
    /// Timed work, on every turn of the loop. Whether anything changed.
    fn tick(&mut self, _now: Instant) -> Result<bool> {
        Ok(false)
    }
    /// When [`Self::tick`] is next due.
    fn due(&self) -> Option<Instant> {
        None
    }
    /// Takes what came at [`Self::wake_fd`]. Whether anything changed.
    fn drain(&mut self) -> bool {
        false
    }
    /// A descriptor of the harness's own that wakes the loop.
    fn wake_fd(&self) -> Option<RawFd> {
        None
    }
}

/// Hands on what the worker's socket took, and gives up what waited too long. Returns whether
/// a command changed the keeper's state.
fn serve<S: Speaker>(speaker: &mut S, socket: &Socket) -> Result<bool> {
    let mut changed = false;
    loop {
        if let Some(command) = speaker
            .desk_mut()
            .host
            .pending
            .as_mut()
            .and_then(|pending| {
                pending.dispatched |= pending.command.is_some();
                pending.command.take()
            })
        {
            speaker.asked(&command);
            changed = true;
        }
        match socket.listener.accept() {
            Ok((stream, _)) => {
                let _ = speaker.desk_mut().host.external(stream);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(error) => return Err(error.into()),
        }
    }
    let waited = |pending: &super::wire::Pending| Instant::now() >= pending.deadline;
    if speaker.desk_mut().host.pending.as_ref().is_some_and(waited) {
        if !speaker.overdue() {
            speaker.desk_mut().host.expire();
        }
        changed = true;
    }
    Ok(changed)
}

/// Runs as the next keeper of the program `pid`: nothing is told, as nobody waits for it.
fn adopt<S: Speaker>(pid: u32) -> Result<()> {
    let (mut held, noted) = adopt::take::<S>(pid)?;
    let before = S::before(&noted.session);
    let session = noted.session.clone();
    keep(&session, &mut held, |host| next::<S>(host, before, noted))
}

/// The harness's side of a program that runs, from what the keeper before `noted`.
fn next<S: Speaker>(
    mut host: Host<S::Harness>,
    before: S::Before,
    noted: native::Kept,
) -> Result<S> {
    host.rows = noted.rows.into();
    S::taken_over(host, before, &noted.parts)
}

/// Records why the program `pid` has lost its keeper.
fn not_kept(provider: &str, pid: u32, error: &anyhow::Error) {
    let state = vendetta_protocol_rt::state_directory();
    native::record_failure(&state, provider, &format!("Keeper of {pid}: {error:#}"));
}

/// The most workflow text accepted on stdin at launch (1 MiB).
const MAX_INSTRUCTIONS: u64 = 1024 * 1024;

/// The `keep` command: runs as the keeper of a new program: one line on stdout says it runs, `{pid, start}`; an error
/// before that says why none does, and none runs then.
pub fn run<S: Speaker>(arguments: &[String]) -> Result<()> {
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
        return adopt::<S>(pid).inspect_err(|error| not_kept(S::ID, pid, error));
    }
    if let [flag, command @ ..] = arguments
        && flag == "--check"
    {
        return launch::<S>(command)?.check();
    }
    let (instructions, arguments) = match arguments {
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
    let launch = launch::<S>(arguments)?;
    S::alone(launch.session())?;
    let before = match launch.resumed() {
        true => S::before(launch.session()),
        false => Default::default(),
    };
    let pipes = Pipes::make(&native::keep_directory(), &nonce()?)?;
    let (program, errors) = match start::start(launch.command(), &pipes) {
        Ok(started) => started,
        Err(error) => {
            pipes.remove();
            return Err(error);
        }
    };
    let mut held = Held::started(program, pipes);
    held.errors = Some(errors);
    let kept = keep(launch.session(), &mut held, |host| {
        S::started(host, before, &launch, &instructions)
    });
    let ended = !held.told && !held.runs();
    let errors = held.errors.take();
    if let (Err(error), true) = (&kept, held.told) {
        // Nobody reads what it says any more.
        not_kept(S::ID, held.pid, error);
    }
    // Before the error is told: with it, nothing runs.
    drop(held);
    match kept {
        Err(error) if ended => {
            bail!(
                "{}",
                errors
                    .and_then(|errors| start::why_it_ended(S::NAME, errors))
                    .unwrap_or(format!("{error:#}"))
            )
        }
        kept => kept,
    }
}

/// A program and its pipes. Its end alone decides what becomes of them, however the keeper stops:
/// one nobody was told of is ended, and one that is known goes on, with its pipes and what is
/// noted of it, which the worker looks after then.
pub(crate) struct Held {
    /// None of one another keeper started.
    pub(crate) child: Option<Child>,
    pub(crate) pid: u32,
    pub(crate) start: String,
    pub(crate) pipes: Pipes,
    /// Whoever started this knows that it runs.
    pub(crate) told: bool,
    /// What it writes to stderr, for whoever starts it, until they know that it runs.
    pub(crate) errors: Option<std::fs::File>,
    /// It may have half a line, which the next one ends it with.
    pub(crate) half: bool,
    /// As last written.
    pub(crate) noted: Vec<u8>,
}

impl Held {
    pub(crate) fn started(program: Child, pipes: Pipes) -> Self {
        Self {
            pid: program.id(),
            start: vendetta_protocol_rt::process::process_start(program.id()),
            child: Some(program),
            told: false,
            errors: None,
            half: false,
            noted: Vec::new(),
            pipes,
        }
    }
    pub(crate) fn runs(&mut self) -> bool {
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
            // With what it started, such as the program itself under a wrapper: it leads its group.
            // SAFETY: its own child, not reaped yet, so the group is still its.
            unsafe { libc::kill(-(self.pid as libc::pid_t), libc::SIGKILL) };
            let _ = self.child.as_mut().map(Child::wait);
        }
        if !self.told && !self.runs() {
            self.pipes.remove();
        }
    }
}

/// Keeps the program `held` until it ends, or a newer build of this program is to; `speaker` makes
/// the harness's side of it.
fn keep<S: Speaker>(
    session: &str,
    held: &mut Held,
    speaker: impl FnOnce(Host<S::Harness>) -> Result<S>,
) -> Result<()> {
    let (root, start) = (held.pid, held.start.clone());
    let executable = Executable::current()?;
    let becomes = Instant::now() + BECOMES;
    while native::verify_root(root, &start, S::is_program).is_err() {
        ensure!(held.runs(), "{} ended as it started", S::NAME);
        ensure!(
            Instant::now() < becomes,
            "The program configured for {} starts it as another process, which can't run without a terminal yet",
            S::NAME
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let directory = native::directory()?;
    private_dir(&directory)?;
    let records = vendetta_protocol_rt::records_directory();
    let helper_start = vendetta_protocol_rt::process::process_start(std::process::id());
    ensure!(!helper_start.is_empty(), "Missing helper lifetime");
    let socket = Socket::bind(
        directory.join(format!("{}-{root}-{start}.sock", S::ID)),
        root,
        &start,
        &helper_start,
    )?;
    let record = records.join(format!(
        "{}{}-{helper_start}.json",
        native::record_prefix(S::ID, root, &start),
        std::process::id()
    ));
    let prior = earlier(&records, S::ID, root, &start, &record);
    let identity = Identity {
        provider: S::ID.to_string(),
        pid: root,
        process_start: start.clone(),
        session_id: session.to_owned(),
    };
    let mut host = Host::new(identity, record, &prior)?;
    host.headless = true;
    let mut speaker = speaker(host)?;
    let mut prior = Some(prior);
    let first_answer = Instant::now() + FIRST_ANSWER;
    let mut tick = Instant::now();
    loop {
        let ended = !held.runs();
        let mut changed = false;
        for line in held.pipes.read()? {
            changed |= speaker.heard(&line);
        }
        if ended {
            speaker.gone();
            held.note(&speaker)?;
            speaker.desk_mut().host.invalidate();
            let _ = speaker.desk_mut().host.persist();
            ensure!(held.told, "{} ended as it started", S::NAME);
            return Ok(());
        }
        // Told already, it stays and takes no message.
        if let Some(why) = speaker.unfit().filter(|_| !held.told) {
            bail!(why);
        }
        changed |= speaker.drain();
        changed |= serve(&mut speaker, &socket)?;
        let now = Instant::now();
        changed |= speaker.tick(now)?;
        speaker.desk_mut().host.serve_reads(now);
        let mut beat = false;
        if now >= tick {
            tick = now + TICK;
            beat = true;
            if !vendetta_protocol_rt::process::suspended(root) {
                speaker.desk_mut().host.healthy = Some(now);
            }
            if speaker.desk_mut().host.judge_servers(now) {
                speaker.settle();
            }
            let rests =
                held.pipes.rests() && speaker.desk().rests() && speaker.opened() && speaker.rests();
            if held.told && rests && executable.replaced() {
                // The worker starts the next one; what was last told stands meanwhile.
                held.note(&speaker)?;
                return speaker.desk_mut().host.write(true);
            }
        }
        // A program that names its conversation itself is not told of, nor noted, before it did.
        let named = !speaker.desk().host.identity.session_id.is_empty();
        ensure!(
            named || now < first_answer,
            "{} named no conversation in time",
            S::NAME
        );
        // What the keeper before told stands until the program answered this one.
        if named
            && (changed || beat || speaker.desk().host.written.is_none())
            && (!speaker.joining() || now >= first_answer)
        {
            speaker.desk_mut().host.persist()?;
            if let Some(prior) = prior.take() {
                prune(&prior);
            }
        }
        let outgoing = !speaker.desk().out.is_empty();
        for line in speaker.desk_mut().out.drain(..) {
            held.pipes.say(&line)?;
        }
        if named && (changed || outgoing || held.half || held.noted.is_empty()) {
            // Noted before the program gets it. One it answered had no half line.
            held.half = held.pipes.may_break() || held.half && !speaker.opened();
            held.note(&speaker)?;
        }
        held.pipes.flush()?;
        if !held.told && named && (speaker.opened() || now >= first_answer) {
            let mut starter = std::io::stdout();
            writeln!(starter, "{}", json!({"pid": root, "start": start}))?;
            starter.flush()?;
            held.told = true;
            held.errors = None;
            start::let_go()?;
        }
        let mut deadline = tick;
        if let Some(pending) = &speaker.desk().host.pending {
            deadline = deadline.min(pending.deadline);
        }
        if let Some(due) = speaker.desk().host.reads.due() {
            deadline = deadline.min(due);
        }
        if let Some(due) = speaker.due() {
            deadline = deadline.min(due);
        }
        held.pipes
            .wait(&socket.listener, speaker.wake_fd(), deadline)?;
    }
}

#[cfg(test)]
mod tests;
