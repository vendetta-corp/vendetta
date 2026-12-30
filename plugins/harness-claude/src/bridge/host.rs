//! The Mod's side of the record and socket: what it posts, and its poll left open for a command.

use super::http::{readable, respond_http};
use super::jobs::Jobs;
use super::pipe::{Event, answer};
use super::side::{Host, Told};
use super::wire::{
    Asked, Call, CommandList, Ended, Fate, Held, PolicyNote, Poll, ReplyText, Sent, Settle, Stored,
};
use super::{BODY_LIMIT, HOLD, QUIET_HOLD, valid_cwd};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    ops::{Deref, DerefMut},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::{Duration, Instant},
};
use vendetta_harness::Reported;
use vendetta_harness::native::{self, Delivery, StoredRow, Usage};
use vendetta_harness::status::{Background, BackgroundKind, MAX_BACKGROUND};
use vendetta_harness::wire::row_source;
use vendetta_keeper::host::asked;
use vendetta_keeper::transport::respond_external;
use vendetta_keeper::wire::{Identity, Settlement, command_id};
use vendetta_keeper::{MAX_FATES, parent, peer, valid_session};
use vendetta_protocol::State;

/// A Claude in a terminal, as its Mod tells of it.
pub(super) struct Mod {
    pub(super) host: Host,
    pub(super) seq: u64,
    /// Whether the Mod was told that someone reads along.
    pub(super) reads_told: bool,
    /// What goes to the Mod over its pipe next, a line each ([`super::pipe`]).
    pub(super) out: Vec<Value>,
    /// The version the Mod says it is.
    pub(super) version: Option<String>,
    /// It was idle on another version than is installed when last looked at.
    pub(super) behind: bool,
}

impl Deref for Mod {
    type Target = Host;
    fn deref(&self) -> &Host {
        &self.host
    }
}

impl DerefMut for Mod {
    fn deref_mut(&mut self) -> &mut Host {
        &mut self.host
    }
}

impl Mod {
    /// A helper's of the Claude `identity` names, which keeps its record at `hook`; `prior` are the
    /// records earlier helpers of it left.
    pub(super) fn new(
        identity: Identity,
        hook: PathBuf,
        prior: &[(PathBuf, bool)],
    ) -> Result<Self> {
        let mut host = Host::new(identity, hook, prior)?;
        let watchers = (host.working.1.iter())
            .filter(|work| work.kind == BackgroundKind::Monitor)
            .map(|work| work.id.clone());
        let since = vendetta_protocol_rt::process::started_ms(&host.identity.process_start);
        host.own.jobs = Jobs::new(since.unwrap_or_default(), watchers);
        Ok(Self {
            host,
            seq: 0,
            reads_told: false,
            out: Vec::new(),
            version: None,
            behind: false,
        })
    }
    /// Marks the record of a session that keeps another Mod than `installed`. Claude
    /// reloads a changed Mod within a second once idle, which ends this helper: one still
    /// idle on the old one a whole look later does not reload by itself.
    pub(super) fn look_installed(&mut self, installed: Option<&str>) -> Result<()> {
        let idle = self.fresh() && (self.snapshot.as_ref()).is_some_and(|s| s.state == State::Idle);
        let behind = idle && installed.is_some_and(|new| self.version.as_deref() != Some(new));
        self.host.outdated = behind && self.behind;
        self.behind = behind;
        self.persist()
    }
    /// The Mod is not heard any more: its poll ends too.
    pub(super) fn invalidate(&mut self) {
        self.host.invalidate();
        self.end_held();
    }
    /// One command of the worker's, or the Mod's own note.
    pub(super) fn external(&mut self, stream: UnixStream) -> Result<()> {
        let (bytes, stream) = asked(stream)?;
        match serde_json::from_slice::<PolicyNote>(&bytes) {
            Ok(note) => self.policy_waits(note, stream),
            Err(_) => self.host.take(&bytes, stream),
        }
    }
    /// The poll `bytes`, answered with `reply`, if it is left open instead.
    /// With no state known it is answered at once, which has the Mod send it.
    pub(super) fn holds(&self, path: &str, bytes: &[u8], reply: &Value) -> Option<Poll> {
        (path == "/poll"
            && reply["command"].is_null()
            && reply["again"].is_null()
            && self.snapshot.is_some())
        .then(|| serde_json::from_slice::<Poll>(bytes).ok())
        .flatten()
        .filter(|poll| poll.wait && !(poll.turn && self.rests()))
    }
    /// Leaves the poll `asked` open until a command comes ([`Host::release`]).
    pub(super) fn hold(&mut self, asked: Asked, poll: &Poll) {
        self.host.own.held = Some(Held {
            asked,
            since: Instant::now(),
            long: poll.long,
            turn: poll.turn,
        });
    }
    /// How long `held` stays open: a session that no longer idles has its Mod asked sooner.
    pub(super) fn hold_for(&self, held: &Held) -> Duration {
        let idle = (self.snapshot.as_ref()).is_some_and(|s| matches!(s.state, State::Idle));
        if held.long && idle { QUIET_HOLD } else { HOLD }
    }
    /// Ends the open poll once a command came, or after [`Self::hold_for`]: the Mod asks
    /// again at once, and that request takes the command. One given to the open
    /// poll itself would be lost, or run late, in a Claude that hangs.
    pub(super) fn release(&mut self) {
        let Some(held) = &self.host.own.held else {
            return;
        };
        let now = Instant::now();
        let waits = self.pending.as_ref().is_some_and(|p| p.command.is_some());
        if matches!(&held.asked, Asked::Http(stream) if readable(stream)) {
            self.host.own.held = None;
        } else if waits || self.untold() || now >= held.since + self.hold_for(held) {
            self.end_held();
        } else if held.turn && self.rests() {
            // Not to be asked again at once, but at the Mod's next heartbeat.
            let answer = self.poll_answer(None);
            self.answer_held(&answer);
        } else {
            return;
        }
        self.healthy = Some(now);
    }
    /// Whether the Mod still has to hear that someone reads along, or no longer does.
    fn untold(&self) -> bool {
        self.reads_told != self.reads_along
            && self.snapshot.as_ref().is_some_and(|snapshot| snapshot.live)
    }
    /// A poll's answer, which also says whether someone reads the reply along.
    fn poll_answer(&mut self, command: Option<Value>) -> Value {
        self.reads_told = self.reads_along;
        let mut answer = json!({"v":1,"command":command});
        if self.reads_along {
            answer["live"] = json!(true);
        }
        answer
    }
    /// A suspended Claude keeps its poll open and reads nothing: the poll no
    /// longer says that the Mod is there. On the pipe it is answered, which the
    /// Mod reads as it goes on, and asks again.
    pub(super) fn suspended(&mut self) {
        match self.host.own.held.as_ref().map(|held| &held.asked) {
            None => return,
            Some(Asked::Pipe(_)) => self.end_held(),
            Some(Asked::Http(_)) => self.host.own.held = None,
        }
        self.healthy = Some(Instant::now());
    }
    /// The Mod's pipe closed, and with it a poll left open there.
    pub(super) fn closed(&mut self) {
        if matches!(&self.host.own.held, Some(held) if matches!(held.asked, Asked::Pipe(_))) {
            self.host.own.held = None;
            self.healthy = Some(Instant::now());
        }
    }
    /// One line of the Mod's pipe; what answers it goes to [`Self::out`].
    pub(super) fn heard(&mut self, line: &[u8]) -> Result<()> {
        let event: Event = serde_json::from_slice(line)?;
        ensure!(event.v == 1, "Bridge version mismatch");
        let path = format!("/{}", event.event);
        ensure!(
            event.n.is_some() || path != "/poll",
            "A poll without a number would lose its command"
        );
        let result = if line.len() > BODY_LIMIT {
            Err(anyhow::anyhow!("Event exceeds limit"))
        } else {
            self.control(&path, line)
        };
        let Some(n) = event.n else {
            return Ok(());
        };
        if let Ok(reply) = &result
            && let Some(poll) = self.holds(&path, line, reply)
        {
            self.hold(Asked::Pipe(n), &poll);
            return Ok(());
        }
        self.out.push(answer(n, result));
        Ok(())
    }
    fn end_held(&mut self) {
        if self.host.own.held.is_some() {
            let mut answer = self.poll_answer(None);
            answer["again"] = json!(true);
            self.answer_held(&answer);
        }
    }
    fn answer_held(&mut self, reply: &Value) {
        match self.host.own.held.take().map(|held| held.asked) {
            Some(Asked::Http(mut stream)) => respond_http(&mut stream, Ok(reply.clone())),
            Some(Asked::Pipe(n)) => self.out.push(answer(n, Ok(reply.clone()))),
            None => (),
        }
    }
    pub(super) fn control(&mut self, path: &str, bytes: &[u8]) -> Result<Value> {
        if self.healthy.is_some() && !self.fresh() {
            self.invalidate();
        }
        match path {
            "/state" => {
                // The Mod reached this helper: the policy has loaded.
                self.host.own.policy_wait = None;
                let sent = Sent::read(bytes)?;
                let mut snapshot = sent.snapshot;
                ensure!(
                    sent.v == 1
                        && sent.seq > self.seq
                        && valid_session(&sent.session_id)
                        && valid_cwd(&sent.cwd),
                    "Invalid state update"
                );
                if let Some(question) = &snapshot.question {
                    question.validate()?;
                }
                ensure!(
                    snapshot.approvals.is_empty() || snapshot.state == State::Approval,
                    "An approval outside one"
                );
                if let Some(todos) = &snapshot.todos {
                    ensure!(snapshot.todos_supported, "Unsupported todos");
                    todos.validate()?;
                }
                ensure!(
                    sent.tools.len() <= 4 && sent.tools.iter().all(Call::valid),
                    "Invalid subagent calls"
                );
                ensure!(
                    snapshot.usage.as_ref().is_none_or(Usage::valid),
                    "Invalid usage"
                );
                ensure!(
                    snapshot.background.len() <= MAX_BACKGROUND
                        && snapshot.background.iter().all(Background::valid),
                    "Invalid background work"
                );
                snapshot.shown = sent.tools.into_iter().map(Call::shown).collect();
                if sent.session_id != self.identity.session_id {
                    self.invalidate();
                    self.settled = None;
                    self.commands = None;
                    self.host.own.header = None;
                    self.host.own.switching = None;
                    self.host.own.compacted = None;
                    self.reads.clear();
                    self.host.enter(sent.session_id);
                }
                self.seq = sent.seq;
                self.version = sent.version;
                self.host.own.effort = sent.effort;
                self.snapshot = Some(snapshot);
                if let Some(left) = sent.left {
                    self.host.own.jobs.turn_left(left);
                }
                self.note_header();
                self.note_compacted();
                self.healthy = Some(Instant::now());
                self.judge_servers(Instant::now());
                self.persist()?;
                Ok(json!({"v":1,"ok":true}))
            }
            "/commands" => {
                let list: CommandList = serde_json::from_slice(bytes)?;
                ensure!(
                    list.v == 1 && list.session_id == self.identity.session_id,
                    "Stale command list"
                );
                Reported::validate(&list.commands)?;
                self.commands = Some(list.commands);
                Ok(json!({"v":1,"ok":true}))
            }
            "/poll" => {
                let poll: Poll = serde_json::from_slice(bytes)?;
                ensure!(
                    poll.v == 1 && poll.session_id == self.identity.session_id,
                    "Stale poll"
                );
                // Poll proves liveness, but cannot revive a snapshot invalidated by staleness.
                self.healthy = Some(Instant::now());
                self.persist()?;
                // Parsing and persistence can cross the deadline checked by the event loop.
                // An expired command that has never left this process is definitely rejected.
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|pending| Instant::now() >= pending.deadline)
                {
                    self.expire();
                }
                let mut command = self.pending.as_mut().and_then(|pending| {
                    let mut command = pending.command.take()?;
                    pending.dispatched = true;
                    // How long until this helper gives up on it.
                    let left = pending.deadline.saturating_duration_since(Instant::now());
                    command["left_ms"] = json!(left.as_millis() as u64);
                    Some(command)
                });
                // Its answer lists what the Mod knows only in part.
                if let Some(command) = &mut command
                    && command["text"].as_str().map(str::trim) == Some("/tasks")
                {
                    command["background"] = json!(self.background);
                }
                // One left open would not say it: asked again, it is.
                let again = command.is_none() && self.untold();
                let mut answer = self.poll_answer(command);
                if again {
                    answer["again"] = json!(true);
                }
                Ok(answer)
            }
            "/text" => {
                let reply: ReplyText = serde_json::from_slice(bytes)?;
                ensure!(
                    reply.v == 1 && reply.session_id == self.identity.session_id,
                    "Another session's reply"
                );
                for piece in reply.pieces {
                    if !piece.gone {
                        self.reads.write(piece.block, &piece.text, piece.whole);
                    } else {
                        self.reads.take_back(piece.block);
                    }
                    if let Some(source) = piece.source {
                        self.reads.stored(piece.block, &row_source(&source, 0));
                    }
                }
                Ok(json!({"v":1,"ok":true}))
            }
            "/settle" => {
                let settle: Settle = serde_json::from_slice(bytes)?;
                ensure!(
                    settle.v == 1 && settle.session_id == self.identity.session_id,
                    "Stale settlement"
                );
                if let Some((id, session, status)) = &self.settled
                    && id == &settle.id
                    && session == &settle.session_id
                    && *status == Settlement::Accepted
                    && settle.status == Settlement::Accepted
                    // Asked again under its id, it settles again.
                    && self.pending.as_ref().is_none_or(|p| p.id != settle.id)
                {
                    return Ok(json!({"v":1,"ok":true}));
                }
                ensure!(
                    self.pending.as_ref().is_some_and(|p| p.dispatched
                        && p.id == settle.id
                        && p.session_id == settle.session_id
                        && Instant::now() < p.deadline),
                    "Unknown settlement"
                );
                self.finish(settle.status, settle.delivery, settle.output);
                Ok(json!({"v":1,"ok":true}))
            }
            "/delivery" => {
                let fate: Fate = serde_json::from_slice(bytes)?;
                ensure!(
                    fate.v == 1
                        && fate.session_id == self.identity.session_id
                        && command_id(&fate.id)
                        && fate.state != Delivery::Waiting,
                    "Invalid prompt delivery"
                );
                self.report(fate.id, fate.state);
                Ok(json!({"v":1,"ok":true}))
            }
            "/row" => {
                let stored: Stored = serde_json::from_slice(bytes)?;
                ensure!(
                    stored.v == 1
                        && stored.session_id == self.identity.session_id
                        && !stored.row.is_empty()
                        && stored.row.len() <= 128
                        && stored.prompts.iter().all(|prompt| command_id(&prompt.id)),
                    "Invalid stored row"
                );
                for prompt in stored.prompts {
                    let row = StoredRow {
                        id: prompt.id,
                        row: stored.row.clone(),
                        part: prompt.part,
                    };
                    if !self.rows.contains(&row) {
                        self.rows.push_back(row);
                    }
                }
                let old = self.rows.len().saturating_sub(MAX_FATES);
                self.rows.drain(..old);
                Ok(json!({"v":1,"ok":true}))
            }
            "/decision" => {
                let ended: Ended = serde_json::from_slice(bytes)?;
                ensure!(
                    ended.v == 1
                        && ended.session_id == self.identity.session_id
                        && [(&ended.call, 128), (&ended.tool, 256)]
                            .iter()
                            .all(|(name, most)| !name.is_empty() && name.len() <= *most),
                    "Invalid decision"
                );
                if self
                    .dialog_ends
                    .iter()
                    .all(|known| known.call != ended.call)
                {
                    self.dialog_ends.push_back(native::DialogEnd {
                        call: ended.call,
                        tool: ended.tool,
                        allowed: ended.allowed,
                        at_ms: chrono::Utc::now().timestamp_millis(),
                        subagent: ended.subagent,
                        owner: ended.owner,
                    });
                }
                let old = self.dialog_ends.len().saturating_sub(MAX_FATES);
                self.dialog_ends.drain(..old);
                Ok(json!({"v":1,"ok":true}))
            }
            _ => bail!("Invalid control route"),
        }
    }
    /// The Mod's note that Claude refuses its posts until its policy loads, from
    /// a process it started: a child of this helper's Claude, never another's.
    fn policy_waits(&mut self, request: PolicyNote, mut stream: UnixStream) -> Result<()> {
        ensure!(
            request.v == 1 && request.identity == self.identity,
            "Stale interactive identity"
        );
        ensure!(
            parent(peer(&stream)?.0)? == self.identity.pid,
            "Policy note from another process"
        );
        // Each note holds the wait a while longer; a new one shows at once.
        if self.host.own.policy_wait.replace(Instant::now()).is_none() {
            self.persist()?;
        }
        respond_external(&mut stream, &json!({"v": 1, "ok": true}));
        Ok(())
    }
}
