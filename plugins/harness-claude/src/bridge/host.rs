//! Session state machine, record persistence, and control/external handlers for the Claude Mod bridge.

use super::pipe::{Event, answer};
use super::transport::{DeadlineReader, read_line, readable, respond_external, respond_http};
use super::wire::{
    Asked, Call, CommandList, Compacted, Ended, External, Fate, HeaderEffort, Held, Identity,
    MAX_OUTPUT_CHARS, Operation, Pending, Poll, Queued, ReplyText, Settle, Settlement, Snapshot,
    Stored, SwitchLines, Switching, command_id,
};
use super::{
    BEAT, BODY_LIMIT, EXTERNAL_LIMIT, FRESH, HOLD, ID, IO_TIME, MAX_FATES, Observed,
    POLICY_WAIT_FOR, QUIET_HOLD, background_shells, carried, command_time, first_session, limit,
    login_renewed, nonce, parent, peer, store, uid, valid_cwd, valid_session, without_shells,
    working,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::PathBuf,
    time::{Duration, Instant},
};
use vendetta_harness::Reported;
use vendetta_harness::native::{self, Delivery, Known, Naming, NativeRecord, StoredRow, Usage};
use vendetta_harness::status::{Background, BackgroundKind, HookRecord, MAX_BACKGROUND};
use vendetta_protocol::State;

pub(super) struct Host {
    pub(super) identity: Identity,
    /// Its Claude runs without a terminal, under a keeper ([`super::keep`]).
    pub(super) headless: bool,
    /// The first session this Claude had, over every helper of it
    /// (`NativeRecord::first_session`).
    pub(super) first_session: String,
    pub(super) seq: u64,
    pub(super) snapshot: Option<Snapshot>,
    pub(super) healthy: Option<Instant>,
    pub(super) pending: Option<Pending>,
    pub(super) settled: Option<(String, String, Settlement)>,
    /// Who reads the reply as it is written.
    pub(super) reads: super::reads::Reads,
    pub(super) reads_along: bool,
    /// Whether the Mod was told that someone reads along.
    pub(super) reads_told: bool,
    pub(super) hook: PathBuf,
    pub(super) hook_inode: Option<(u64, u64)>,
    /// The record last written, its heartbeat left out, and when: a poll that
    /// changes only the heartbeat writes it again after [`BEAT`].
    pub(super) written: Option<(Vec<u8>, Instant)>,
    /// The last write of the record failed, its failure noted once.
    pub(super) unwritten: bool,
    /// The persisted observation and when it last changed.
    pub(super) observed: Option<Observed>,
    /// The session, and the work other than shells last named there.
    pub(super) working: (String, Vec<Background>),
    /// The session's slash commands, as the Mod last sent them.
    pub(super) commands: Option<Vec<Reported>>,
    /// The newest fates the Mod reported of accepted prompts, by command id.
    pub(super) deliveries: VecDeque<(String, Delivery)>,
    /// The newest accepted prompts the Mod saw stored, by command id.
    pub(super) rows: VecDeque<StoredRow>,
    /// The newest dialogs the Mod saw the owner answer.
    pub(super) dialog_ends: VecDeque<native::DialogEnd>,
    /// Whether each background shell serves, by task id ([`Host::judge_servers`]).
    pub(super) serving: HashMap<String, vendetta_harness::serving::Judge>,
    /// The background shells running under Claude now, by task id, sorted: work
    /// even when the Mod does not name it, as a reloaded Mod knows nothing of
    /// the turn that started it.
    pub(super) shells: Vec<String>,
    /// Which commands and watchers the transcript says were left running, and which are over.
    pub(super) jobs: super::jobs::Jobs,
    /// The background work the record last named.
    pub(super) background: Vec<Background>,
    /// Since when the Mod waits on Claude's organization policy, which refuses
    /// its posts until it loads; ends at the Mod's next state (#255).
    pub(super) policy_wait: Option<Instant>,
    /// The Mod's poll waiting for a command: while it is open, the Mod is there.
    pub(super) held: Option<Held>,
    /// What goes to the Mod over its pipe next, a line each ([`super::pipe`]).
    pub(super) out: Vec<Value>,
    /// The model and effort Claude's header last named.
    pub(super) header: Option<HeaderEffort>,
    pub(super) switching: Option<Switching>,
    pub(super) switches: SwitchLines,
    /// A compaction that ended, until the transcript tells of it.
    pub(super) compacted: Option<Compacted>,
    /// When either last changed, or the context was compacted, as the record tells it.
    pub(super) choice_ms: Option<i64>,
    /// The usage limit whose reset time was already worked out, and when it resets: kept until the
    /// limit clears so wall time passing the reset never drops `limit_resets_ms`.
    pub(super) limit_resets: Option<(limit::Hit, Option<i64>)>,
}

impl Host {
    /// A helper's of the Claude `identity` names, which keeps its record at `hook`; `prior` are the
    /// records earlier helpers of it left.
    pub(super) fn new(
        identity: Identity,
        hook: PathBuf,
        prior: &[(PathBuf, bool)],
    ) -> Result<Self> {
        let (root, start) = (identity.pid, identity.process_start.clone());
        let observed = carried(prior, root, &start);
        let working = working(prior, root, &start);
        let watchers = (working.1.iter())
            .filter(|work| work.kind == BackgroundKind::Monitor)
            .map(|work| work.id.clone());
        let since = vendetta_protocol_rt::process::started_ms(&start).unwrap_or_default();
        let jobs = super::jobs::Jobs::new(since, watchers);
        Ok(Self {
            first_session: first_session(prior, root, &start)
                .unwrap_or_else(|| identity.session_id.clone()),
            identity,
            headless: false,
            seq: 0,
            snapshot: None,
            healthy: None,
            pending: None,
            settled: None,
            hook,
            hook_inode: None,
            written: None,
            unwritten: false,
            jobs,
            background: Vec::new(),
            working,
            commands: None,
            deliveries: VecDeque::new(),
            rows: VecDeque::new(),
            dialog_ends: VecDeque::new(),
            serving: HashMap::new(),
            shells: Vec::new(),
            policy_wait: None,
            held: None,
            out: Vec::new(),
            header: None,
            switching: None,
            compacted: None,
            switches: Default::default(),
            choice_ms: observed.as_ref().and_then(|was| was.choice_ms),
            limit_resets: None,
            observed,
            reads: super::reads::Reads::new(super::nonce()?),
            reads_along: false,
            reads_told: false,
        })
    }
    pub(super) fn fresh(&self) -> bool {
        self.held.is_some() || self.healthy.is_some_and(|at| at.elapsed() < FRESH)
    }
    /// Whether the Mod can be asked about the prompt of command id `prompt` now.
    fn names_prompt(&self, prompt: &str) -> bool {
        self.fresh()
            && self.pending.is_none()
            && prompt.len() == 32
            && prompt
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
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
        self.held = Some(Held {
            asked,
            since: Instant::now(),
            long: poll.long,
            turn: poll.turn,
        });
    }
    /// Whether no turn is at work.
    fn rests(&self) -> bool {
        (self.snapshot.as_ref())
            .is_none_or(|s| matches!(s.state, State::Idle | State::Limited | State::Unknown))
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
        let Some(held) = &self.held else {
            return;
        };
        let now = Instant::now();
        let waits = self.pending.as_ref().is_some_and(|p| p.command.is_some());
        if matches!(&held.asked, Asked::Http(stream) if readable(stream)) {
            self.held = None;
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
    pub(super) fn serve_reads(&mut self, now: Instant) {
        self.reads_along = self.reads.answer(now);
    }
    /// A read of the reply being written: answered as there is more of it.
    fn read_live(&mut self, request: External, mut stream: UnixStream) -> Result<()> {
        let mut response = self.response();
        let Operation::Live { after, wait_ms } = request.op else {
            bail!("Invalid live read");
        };
        if request.v != 1 || request.identity != self.identity {
            // By the identity it asked for, which is how it knows the answer for its own.
            response["identity"] = json!(request.identity);
            super::reads::stale(&mut response);
        } else if !self.live() {
            response["supported"] = json!(false);
        } else {
            self.reads.wait(stream, response, after, wait_ms);
            return Ok(());
        }
        respond_external(&mut stream, &response);
        Ok(())
    }
    /// Whether the Mod sends the reply's text: supposed until its first state says.
    fn live(&self) -> bool {
        self.snapshot.as_ref().is_none_or(|snapshot| snapshot.live)
    }
    /// A suspended Claude keeps its poll open and reads nothing: the poll no
    /// longer says that the Mod is there. On the pipe it is answered, which the
    /// Mod reads as it goes on, and asks again.
    pub(super) fn suspended(&mut self) {
        match self.held.as_ref().map(|held| &held.asked) {
            None => return,
            Some(Asked::Pipe(_)) => self.end_held(),
            Some(Asked::Http(_)) => self.held = None,
        }
        self.healthy = Some(Instant::now());
    }
    /// The Mod's pipe closed, and with it a poll left open there.
    pub(super) fn closed(&mut self) {
        if matches!(&self.held, Some(held) if matches!(held.asked, Asked::Pipe(_))) {
            self.held = None;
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
        if self.held.is_some() {
            let mut answer = self.poll_answer(None);
            answer["again"] = json!(true);
            self.answer_held(&answer);
        }
    }
    fn answer_held(&mut self, reply: &Value) {
        match self.held.take().map(|held| held.asked) {
            Some(Asked::Http(mut stream)) => respond_http(&mut stream, Ok(reply.clone())),
            Some(Asked::Pipe(n)) => self.out.push(answer(n, Ok(reply.clone()))),
            None => (),
        }
    }
    pub(super) fn ready(&self) -> bool {
        self.fresh()
            && self.pending.is_none()
            && self.snapshot.as_ref().is_some_and(|s| {
                s.can_submit
                    && s.question.is_none()
                    && matches!(s.state, State::Idle | State::Running)
            })
    }
    pub(super) fn response(&self) -> Value {
        json!({"v":1,"identity":self.identity,"ok":true,"images_supported":false,"can_submit":self.ready()})
    }
    pub(super) fn finish(
        &mut self,
        status: Settlement,
        delivery: Option<Delivery>,
        output: Option<String>,
    ) {
        if let Some(mut pending) = self.pending.take() {
            let mut response = json!({"v":1,"identity":{"provider":"claude","pid":self.identity.pid,"process_start":self.identity.process_start,"session_id":pending.session_id},"ok":status == Settlement::Accepted,"images_supported":false,"can_submit":false});
            if status == Settlement::Accepted {
                response["submitted"] = json!(true);
                // Closed: the next state may still be on its way.
                if let (Some(answered), Some(snapshot)) = (&pending.approval, &mut self.snapshot) {
                    snapshot.approvals.retain(|open| open.id != *answered);
                }
                // An accepted submission names its fate by its command id.
                if pending.submit
                    && let Some(delivery) = delivery.filter(|d| *d != Delivery::Dropped)
                {
                    response["prompt"] = json!(pending.id);
                    response["delivery"] = json!(delivery);
                }
            } else {
                response["error"] = json!(match status {
                    Settlement::Rejected => "unavailable",
                    Settlement::Invalid => "invalid_answer",
                    Settlement::Terminal => "terminal_prompt",
                    Settlement::Stopped => "stopped",
                    Settlement::Busy => "typing",
                    Settlement::Taken => "taken",
                    Settlement::ReadAndStopped => "read_and_stopped",
                    Settlement::AfterTurn => "after_turn",
                    _ => "uncertain",
                });
                // Its own dialog: it ran.
                if status == Settlement::Terminal && pending.submit && delivery.is_some() {
                    response["submitted"] = json!(true);
                }
                response["rejected"] = json!(matches!(
                    status,
                    Settlement::Rejected
                        | Settlement::Stopped
                        | Settlement::Busy
                        | Settlement::Invalid
                        | Settlement::Taken
                        | Settlement::AfterTurn
                ));
            }
            // Plain text only, bounded; the worker shows it in the chat.
            if let Some(output) = output.filter(|output| {
                (pending.submit || self.headless)
                    && matches!(status, Settlement::Accepted | Settlement::Rejected)
                    && !output.trim().is_empty()
                    && output.chars().count() <= MAX_OUTPUT_CHARS
                    && !output
                        .chars()
                        .any(|c| c.is_control() && c != '\n' && c != '\t')
            }) {
                response["output"] = json!(output);
            }
            respond_external(&mut pending.stream, &response);
            self.settled = Some((pending.id, pending.session_id, status));
        }
    }
    pub(super) fn expire(&mut self) {
        let status = match &self.pending {
            Some(p)
                if p.dispatched && p.queued.as_ref().is_some_and(|q| q.recorded(&p.session_id)) =>
            {
                Settlement::Accepted
            }
            Some(p) if p.dispatched => Settlement::Uncertain,
            _ => Settlement::Rejected,
        };
        // Accepted by its row in Claude's own queue, it waits there.
        self.finish(status, Some(Delivery::Waiting), None);
    }
    /// A fate the Mod reported, kept for the worker to read; the newest 64.
    pub(super) fn report(&mut self, id: String, state: Delivery) {
        self.deliveries.retain(|(known, _)| *known != id);
        if self.deliveries.len() >= MAX_FATES {
            self.deliveries.pop_front();
        }
        self.deliveries.push_back((id, state));
    }
    pub(super) fn invalidate(&mut self) {
        let status = if self.pending.as_ref().is_some_and(|p| p.dispatched) {
            Settlement::Uncertain
        } else {
            Settlement::Rejected
        };
        self.finish(status, None, None);
        self.end_held();
        self.snapshot = None;
        self.healthy = None;
    }
    /// Finds the session's background shells running under Claude, and judges
    /// again which serve: those whose own command holds a listening TCP socket,
    /// steadily ([`vendetta_harness::serving`]). Reads on in the transcript which
    /// jobs were left running. Whether any of it changed.
    pub(super) fn judge_servers(&mut self, now: Instant) -> bool {
        let before = self.servers();
        let running: HashMap<String, u32> = background_shells(self.identity.pid)
            .into_iter()
            .take(MAX_BACKGROUND)
            .collect();
        let mut shells: Vec<String> = running.keys().cloned().collect();
        shells.sort();
        // A shell no longer running is forgotten.
        self.serving.retain(|id, _| running.contains_key(id));
        for (id, pid) in running {
            let listeners = vendetta_harness::serving::listeners(pid);
            self.serving.entry(id).or_default().read(&listeners, now);
        }
        let found = shells != self.shells;
        self.shells = shells;
        // Headless, Claude itself lists what runs.
        let told = !self.headless && {
            let now = chrono::Utc::now().timestamp_millis();
            let turn = !self.rests();
            self.jobs.look(&self.identity.session_id, turn, now)
        };
        found || told || self.servers() != before
    }
    /// The background shells judged servers, sorted.
    pub(super) fn servers(&self) -> Vec<String> {
        let mut servers: Vec<String> = self
            .serving
            .iter()
            .filter(|(_, judge)| judge.serving())
            .map(|(id, _)| id.clone())
            .collect();
        servers.sort();
        servers
    }
    /// Notes a model or effort the header newly names.
    pub(super) fn note_header(&mut self) {
        let Some(now) = self.snapshot.as_ref().and_then(|s| s.effort.clone()) else {
            return;
        };
        if self.header.as_ref() == Some(&now) {
            return;
        }
        let was = self.header.replace(now.clone());
        self.switching = match (was, self.switching.take()) {
            (Some(was), Some(switching)) => Some(switching.then(was, now)),
            (Some(was), None) => Some(Switching::new(was, now)),
            // The first a helper reads is no change. One an earlier helper of the
            // session did not live to tell has its line since that one last did.
            (None, _) => {
                let session = &self.identity.session_id;
                let earlier = self.observed.as_ref().filter(|was| was.session == *session);
                self.switches = SwitchLines::since(earlier.map_or_else(
                    || chrono::Utc::now().timestamp_millis(),
                    |was| was.choice_ms.map_or(was.heard, |told| told + 1),
                ));
                earlier.map(|_| Switching::handed_over(now))
            }
        };
    }
    /// Notes that the compaction last told of is over, as this state says.
    pub(super) fn note_compacted(&mut self) {
        let session = &self.identity.session_id;
        let was = self.observed.as_ref().filter(|was| was.session == *session);
        let compacts = self.snapshot.as_ref().is_some_and(|s| s.compacting);
        if let Some(since) = was.and_then(|was| was.compacting_ms).filter(|_| !compacts) {
            self.compacted = Some(Compacted::new(since));
        }
    }
    /// Tells of a noted change once `agent_info` answers with it, else after
    /// [`super::SWITCH_WAIT`] and again if a switch's line comes later.
    pub(super) fn settle_switch(&mut self) -> Result<()> {
        let session = &self.identity.session_id;
        let mut tell = false;
        if let Some(switching) = &mut self.switching {
            let (now, over) = switching.look(&mut self.switches, session);
            tell = now;
            if over {
                self.switching = None;
            }
        }
        if let Some(compacted) = &mut self.compacted
            && compacted.look(&mut self.switches, session)
        {
            self.compacted = None;
            tell = true;
        }
        if tell {
            let now = chrono::Utc::now().timestamp_millis();
            self.choice_ms = Some(self.choice_ms.map_or(now, |was| now.max(was + 1)));
            self.persist()?;
        }
        Ok(())
    }
    pub(super) fn persist(&mut self) -> Result<()> {
        self.write(false)
    }
    /// Writes the record; `replaced` as this helper exits on an upgrade, so
    /// the state the Mod last reported stands until the next helper reports.
    pub(super) fn write(&mut self, replaced: bool) -> Result<()> {
        let (state, mut background) = match self.snapshot.as_ref().filter(|_| self.fresh()) {
            Some(s) => (s.state, s.background.clone()),
            None => (State::Unknown, Vec::new()),
        };
        // While the Mod can't say, what it last named still counts as working.
        if state == State::Unknown && self.working.0 == self.identity.session_id {
            for work in &self.working.1 {
                if background.len() < MAX_BACKGROUND && !background.iter().any(|w| w.id == work.id)
                {
                    background.push(work.clone());
                }
            }
        }
        self.working = (
            self.identity.session_id.clone(),
            without_shells(&background),
        );
        // Whether a turn runs, as far as is known.
        let turn = match state {
            State::Unknown => self.observed.as_ref().map(|was| was.state),
            state => Some(state),
        }
        .is_some_and(|state| matches!(state, State::Running | State::Approval));
        // A server is judged here, never by the Mod. Before a new keeper has
        // judged a restored shell, what the previous keeper noted stands.
        let serves = |id: &str, was: bool| match self.serving.get(id) {
            Some(judge) => judge.serving(),
            None => self.headless && was,
        };
        for work in &mut background {
            work.serving = work.kind == BackgroundKind::Shell && serves(&work.id, work.serving);
        }
        let add = |background: &mut Vec<Background>, id: &str, kind| {
            if background.len() < MAX_BACKGROUND && !background.iter().any(|work| work.id == id) {
                background.push(Background {
                    id: id.to_owned(),
                    kind,
                    serving: kind == BackgroundKind::Shell && serves(id, false),
                    commands: Vec::new(),
                });
            }
        };
        // The Mod names what the last turn's end left: which of it is over, and
        // what was left running since, the transcript says. A command runs as
        // long as its process does.
        if !self.headless {
            background.retain(|work| match work.kind {
                BackgroundKind::Shell if turn => self.shells.contains(&work.id),
                BackgroundKind::Shell | BackgroundKind::Monitor => !self.jobs.over(&work.id, turn),
                _ => true,
            });
            for (id, kind) in self.jobs.open(turn) {
                if kind != BackgroundKind::Shell || self.shells.iter().any(|shell| shell == id) {
                    add(&mut background, id, kind);
                }
            }
        }
        // A turn that ended with nothing named still working: each background
        // shell running under Claude is its work all the same, as one a subagent
        // started. While a subagent works, the list stands: its own commands run
        // there too.
        if !turn
            && matches!(state, State::Idle | State::Input | State::Unknown)
            && background.iter().all(|work| work.serving)
        {
            for id in &self.shells {
                add(&mut background, id, BackgroundKind::Shell);
            }
        }
        self.background.clone_from(&background);
        let question = self.fresh() && self.snapshot.as_ref().is_some_and(|s| s.question.is_some());
        // The main loop's own state, written as it is with the background work: the
        // worker shows an ended turn with work left running as running
        // (`HookRecord::background_shown`), from when the turn ended.
        let shown = vendetta_harness::status::shown_state(state, question, "", &background);
        // A turn that ended on the usage limit, settled with nothing else open,
        // waits for its reset. The reset time is worked out once and kept until
        // the limit clears, so wall time passing it never drops `limit_resets_ms`.
        let hit = self
            .snapshot
            .as_ref()
            .filter(|_| self.fresh() && !question && matches!(shown, State::Idle | State::Input))
            .and_then(|s| s.limit.as_ref().map(|hit| (hit, s.usage.as_ref())));
        let (state, limit_resets_ms) = match hit {
            Some((hit, usage)) => {
                let resets = match &self.limit_resets {
                    Some((was, Some(at))) if was == hit => Some(*at),
                    _ => {
                        let at = limit::resets_ms(hit, usage, chrono::Utc::now());
                        self.limit_resets = Some((hit.clone(), at));
                        at
                    }
                };
                (State::Limited, resets)
            }
            None => {
                if self.snapshot.as_ref().is_none_or(|s| s.limit.is_none()) {
                    self.limit_resets = None;
                }
                (state, None)
            }
        };
        // A turn that ended on its login refused, settled: whether the login
        // Claude keeps changed since this process read it.
        let auth_failed = self
            .snapshot
            .as_ref()
            .filter(|s| {
                s.auth_failed
                    && self.fresh()
                    && !question
                    && matches!(state, State::Idle | State::Input)
            })
            .map(|_| vendetta_protocol::AuthFailed {
                login_renewed: login_renewed(&self.identity.process_start),
            });
        let waiting = state == State::Unknown
            && self
                .policy_wait
                .is_some_and(|since| since.elapsed() < POLICY_WAIT_FOR);
        let turn_error = self.snapshot.as_ref().is_some_and(|s| {
            s.turn_error && self.fresh() && !question && matches!(state, State::Idle | State::Input)
        });
        let detail = if turn_error {
            "Agent error".to_owned()
        } else {
            native::detail(
                ID,
                match state {
                    State::Running => "running",
                    State::Idle => "idle",
                    State::Input => "input",
                    State::Approval => "approval",
                    State::Limited => "limited",
                    State::Unknown => "unknown",
                },
            )
        };
        let now = chrono::Utc::now().timestamp_millis();
        // Heartbeats prove liveness only; activity time moves on observed changes,
        // a dialog Claude opens in place of another one or an approval that opens
        // or closes beside another too, so the worker reads it (its listing is
        // otherwise the same). Unknown (a restarting helper or
        // a stale Mod) is no activity: it keeps the last known state's time, and
        // so does that state seen again.
        let dialog = self
            .snapshot
            .as_ref()
            .filter(|_| self.fresh())
            .and_then(|s| s.dialog.as_ref())
            .map(|dialog| dialog.id.clone());
        let fresh = self.snapshot.as_ref().filter(|_| self.fresh());
        let turn = fresh.and_then(|s| s.turn.clone());
        let approvals: Vec<String> = fresh
            .map(|s| s.approvals.iter().map(|open| open.id.clone()).collect())
            .unwrap_or_default();
        let was = self.observed.as_ref();
        let approval_ms = was
            .and_then(|was| was.approval_ms)
            .filter(|_| {
                // An earlier helper's record names none: those it told are not new.
                let known = was.and_then(|was| was.approvals.as_ref());
                known.is_none_or(|known| approvals.iter().all(|id| known.contains(id)))
            })
            .or(Some(now))
            .filter(|_| !approvals.is_empty());
        let permission_mode = fresh.and_then(|s| s.permission_mode.clone()).or_else(|| {
            self.observed
                .as_ref()
                .and_then(|was| was.permission_mode.clone())
        });
        let title = fresh.and_then(|s| s.title.clone()).unwrap_or_else(|| {
            self.observed
                .as_ref()
                .filter(|was| was.session == self.identity.session_id)
                .and_then(|was| was.title.clone())
        });
        // Told by the Mod alone, and by each of its reports: one that is not there says nothing,
        // so none is left behind. Beside an unknown state it waits: the last known one keeps its start.
        let compacting_ms = fresh
            .filter(|s| s.compacting && state != State::Unknown)
            .map(|_| {
                self.observed
                    .as_ref()
                    .filter(|was| was.session == self.identity.session_id)
                    .and_then(|was| was.compacting_ms)
                    .unwrap_or(now)
            });
        let updated_ms = match &self.observed {
            Some(was) if state == State::Unknown => was.at,
            Some(was)
                if was.state == state
                    && was.question == question
                    && was.session == self.identity.session_id
                    && was.dialog.as_ref().is_none_or(|was| *was == dialog)
                    && was.approvals.as_ref().is_none_or(|was| *was == approvals)
                    && !matches!((&was.turn, &turn), (Some(was), Some(now)) if was != now) =>
            {
                was.at
            }
            _ => now,
        };
        let known = self
            .observed
            .as_ref()
            .filter(|was| was.state != State::Unknown && was.session == self.identity.session_id)
            .map(|was| Known {
                state: was.state,
                question: was.question,
            });
        let hook = HookRecord {
            provider: ID.to_string(),
            pid: self.identity.pid,
            process_start: self.identity.process_start.clone(),
            shared: false,
            session_id: self.identity.session_id.clone(),
            state,
            activity: None,
            question_pending: Some(question),
            detail,
            updated_ms,
            heartbeat_ms: now,
            cwd: String::new(),
            terminal: Vec::new(),
            stale: false,
            background,
            limit_resets_ms,
            auth_failed,
            background_since_ms: None,
            policy_wait: waiting,
            permission_mode,
            choice_ms: self.choice_ms,
            compacting_ms,
            turn: turn.clone(),
            unseen: fresh.and_then(|s| s.unseen.clone()),
            question_call: None,
            model_moved: None,
            approval_ms,
            headless: self.headless,
            title: title.clone(),
        };
        // As shown: a stale record's last state never lets an idle stop through
        // while background work runs.
        let known = if state == State::Unknown {
            known
        } else {
            Some(Known {
                state: vendetta_harness::status::shown_state(state, question, "", &hook.background),
                question,
            })
        };
        let record = NativeRecord {
            hook,
            known,
            replaced,
            first_session: self.first_session.clone(),
        };
        let missing = match (self.hook_inode, fs::symlink_metadata(&self.hook)) {
            (None, Err(e)) if e.kind() == std::io::ErrorKind::NotFound => false,
            (Some(_), Err(e)) if e.kind() == std::io::ErrorKind::NotFound => true,
            (Some((dev, ino)), Ok(meta))
                if meta.is_file()
                    && meta.uid() == uid()
                    && meta.dev() == dev
                    && meta.ino() == ino =>
            {
                false
            }
            (_, Ok(_)) => bail!("Native marker ownership changed"),
            (_, Err(error)) => {
                if !std::mem::replace(&mut self.unwritten, true) {
                    native::record_failure(
                        &vendetta_protocol_rt::state_directory(),
                        ID,
                        &format!("Native record not written: {error:#}"),
                    );
                }
                return Ok(());
            }
        };
        if missing {
            self.hook_inode = None;
        }
        let quiet = {
            let mut value = serde_json::to_value(&record)?;
            value["heartbeat_ms"] = json!(0);
            serde_json::to_vec(&value)?
        };
        if !replaced
            && !missing
            && !self.unwritten
            && self
                .written
                .as_ref()
                .is_some_and(|(was, at)| *was == quiet && at.elapsed() < BEAT)
        {
            return Ok(());
        }
        // A record that cannot be written (its folder gone, the disk full)
        // goes stale, so the worker reads unknown; the helper serves on and
        // writes it again at the next poll.
        let meta = match store(&self.hook, &serde_json::to_vec(&record)?) {
            Ok(meta) => {
                self.unwritten = false;
                meta
            }
            Err(error) => {
                if !std::mem::replace(&mut self.unwritten, true) {
                    native::record_failure(
                        &vendetta_protocol_rt::state_directory(),
                        ID,
                        &format!("Native record not written: {error:#}"),
                    );
                }
                return Ok(());
            }
        };
        self.hook_inode = Some((meta.dev(), meta.ino()));
        self.written = Some((quiet, Instant::now()));
        if state != State::Unknown || self.observed.is_none() {
            self.observed = Some(Observed {
                state,
                question,
                session: self.identity.session_id.clone(),
                dialog: Some(dialog),
                approvals: Some(approvals),
                approval_ms,
                turn: turn.clone(),
                permission_mode: record.hook.permission_mode.clone(),
                choice_ms: record.hook.choice_ms,
                compacting_ms,
                title,
                heard: record.hook.heartbeat_ms,
                at: updated_ms,
            });
        }
        Ok(())
    }
    pub(super) fn control(&mut self, path: &str, bytes: &[u8]) -> Result<Value> {
        if self.healthy.is_some() && !self.fresh() {
            self.invalidate();
        }
        match path {
            "/state" => {
                // The Mod reached this helper: the policy has loaded.
                self.policy_wait = None;
                let mut snapshot = Snapshot::read(bytes)?;
                ensure!(
                    snapshot.v == 1
                        && snapshot.seq > self.seq
                        && valid_session(&snapshot.session_id)
                        && valid_cwd(&snapshot.cwd),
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
                    snapshot.tools.len() <= 4 && snapshot.tools.iter().all(Call::valid),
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
                snapshot.shown = std::mem::take(&mut snapshot.tools)
                    .into_iter()
                    .map(Call::shown)
                    .collect();
                if snapshot.session_id != self.identity.session_id {
                    self.invalidate();
                    self.settled = None;
                    self.commands = None;
                    self.header = None;
                    self.switching = None;
                    self.compacted = None;
                    self.reads.clear();
                    self.identity.session_id = snapshot.session_id.clone();
                }
                self.seq = snapshot.seq;
                self.snapshot = Some(snapshot);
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
                let command = self.pending.as_mut().and_then(|pending| {
                    let mut command = pending.command.take()?;
                    pending.dispatched = true;
                    // How long until this helper gives up on it.
                    let left = pending.deadline.saturating_duration_since(Instant::now());
                    command["left_ms"] = json!(left.as_millis() as u64);
                    Some(command)
                });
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
                self.reads.heard(reply);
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
    pub(super) fn external(&mut self, mut stream: UnixStream) -> Result<()> {
        // macOS hands on the listener's nonblocking mode.
        stream.set_nonblocking(false)?;
        ensure!(peer(&stream)?.1 == uid(), "External owner mismatch");
        stream.set_read_timeout(Some(IO_TIME))?;
        let bytes = read_line(
            &mut std::io::BufReader::new(DeadlineReader {
                reader: &mut stream,
                deadline: Instant::now() + IO_TIME,
            }),
            EXTERNAL_LIMIT,
        )?;
        let request: External = serde_json::from_slice(&bytes)?;
        if matches!(request.op, Operation::PolicyWait) {
            return self.policy_waits(request, stream);
        }
        if matches!(request.op, Operation::Live { .. }) {
            return self.read_live(request, stream);
        }
        let mut response = self.response();
        let result = self.operation(request, &mut response);
        match result {
            Ok(Some(command)) => {
                let mut command = command;
                let named = command["id"].as_str().map(str::to_owned);
                let id = named.map_or_else(nonce, Ok)?;
                command["id"] = json!(id);
                command["session_id"] = json!(self.identity.session_id);
                let running = self
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.state == State::Running);
                let submit = command["op"] == "submit";
                let queued = (submit && running)
                    .then(|| Queued::new(&self.identity.session_id))
                    .flatten();
                // Running as this helper last heard, the turn may be over in
                // the Mod by now, and the command then runs at once there too.
                let slash = submit
                    && command["text"]
                        .as_str()
                        .is_some_and(|text| text.trim_start().starts_with('/'));
                // Its answer lists what the Mod knows only in part.
                if slash && command["text"].as_str().map(str::trim) == Some("/tasks") {
                    command["background"] = json!(self.background);
                }
                let time = command_time(&command, slash);
                let approval = command["approval_id"].as_str().map(str::to_owned);
                let submit = submit || command["op"] == "type";
                self.pending = Some(Pending {
                    id,
                    session_id: self.identity.session_id.clone(),
                    command: Some(command),
                    stream,
                    deadline: Instant::now() + time,
                    dispatched: false,
                    queued,
                    submit,
                    approval,
                });
            }
            Ok(None) => respond_external(&mut stream, &response),
            Err(_) => {
                response["ok"] = json!(false);
                response["error"] = json!("unavailable");
                response["rejected"] = json!(true);
                respond_external(&mut stream, &response);
            }
        }
        Ok(())
    }
    /// The Mod's note that Claude refuses its posts until its policy loads, from
    /// a process it started: a child of this helper's Claude, never another's.
    fn policy_waits(&mut self, request: External, mut stream: UnixStream) -> Result<()> {
        ensure!(
            request.v == 1 && request.identity == self.identity,
            "Stale interactive identity"
        );
        ensure!(
            parent(peer(&stream)?.0)? == self.identity.pid,
            "Policy note from another process"
        );
        // Each note holds the wait a while longer; a new one shows at once.
        if self.policy_wait.replace(Instant::now()).is_none() {
            self.persist()?;
        }
        respond_external(&mut stream, &json!({"v": 1, "ok": true}));
        Ok(())
    }
    pub(super) fn operation(
        &self,
        request: External,
        response: &mut Value,
    ) -> Result<Option<Value>> {
        ensure!(
            request.v == 1 && request.identity == self.identity,
            "Stale interactive identity"
        );
        match request.op {
            Operation::PolicyWait | Operation::Live { .. } => bail!("Invalid external route"),
            Operation::Inspect => {
                response["live"] = json!(self.live());
                response["deliveries"] = json!(
                    self.deliveries
                        .iter()
                        .map(|(id, state)| json!({"id": id, "state": state}))
                        .collect::<Vec<_>>()
                );
                response["rows"] = json!(self.rows);
                response["dialog_ends"] = json!(self.dialog_ends);
                response["question"] = if self.fresh() {
                    json!(self.snapshot.as_ref().and_then(|s| s.question.as_ref()))
                } else {
                    Value::Null
                };
                if let Some(snapshot) = self.snapshot.as_ref().filter(|_| self.fresh())
                    && let Some(call) = &snapshot.question_call
                {
                    response["question_call"] = json!(call);
                }
                response["approvals"] = match &self.snapshot {
                    Some(snapshot) if self.fresh() => json!(snapshot.approvals),
                    _ => json!([]),
                };
                if let Some(snapshot) = self.snapshot.as_ref().filter(|_| self.fresh()) {
                    response["keeps_ids"] = json!(snapshot.keeps_ids);
                    response["goes_on"] = json!(snapshot.goes_on);
                    if let Some(dialog) = &snapshot.dialog {
                        response["dialog"] = json!(dialog);
                    }
                    if let Some(unseen) = &snapshot.unseen {
                        response["unseen"] = json!(unseen);
                    }
                    if let Some(switch) = &snapshot.switch {
                        response["switch"] = json!(switch);
                    }
                }
                Ok(None)
            }
            Operation::Todos => {
                response["supported"] = json!(
                    self.fresh() && self.snapshot.as_ref().is_some_and(|s| s.todos_supported)
                );
                response["todos"] = if self.fresh() {
                    json!(self.snapshot.as_ref().and_then(|s| s.todos.as_ref()))
                } else {
                    Value::Null
                };
                Ok(None)
            }
            Operation::Tools => {
                response["tools"] = json!(
                    self.snapshot
                        .as_ref()
                        .filter(|_| self.fresh())
                        .map_or(&[][..], |s| s.shown.as_slice())
                );
                response["subagents"] = json!(
                    self.snapshot
                        .as_ref()
                        .filter(|_| self.fresh())
                        .map_or(&[][..], |s| s.subagents.as_slice())
                );
                Ok(None)
            }
            Operation::Usage => {
                // With the Claude configuration it counts for: one account's
                // sessions share their limits.
                response["usage"] = json!(
                    self.snapshot
                        .as_ref()
                        .filter(|_| self.fresh())
                        .and_then(|s| s.usage.as_ref())
                );
                let config = std::env::var_os("CLAUDE_CONFIG_DIR")
                    .filter(|dir| !dir.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| {
                        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude"))
                    })
                    .and_then(|dir| fs::canonicalize(dir).ok());
                response["running"] = json!(
                    self.snapshot
                        .as_ref()
                        .filter(|_| self.fresh())
                        .and_then(|s| s.effort.as_ref())
                        .map(|effort| effort.running(config.as_deref()))
                );
                response["config"] = json!(config);
                Ok(None)
            }
            Operation::Commands => {
                // Only a live Mod's list for this session; reading runs nothing.
                let commands = self.commands.as_ref().filter(|_| self.fresh());
                response["supported"] = json!(commands.is_some());
                response["commands"] = json!(commands);
                Ok(None)
            }
            Operation::Submit {
                text,
                require_idle,
                naming,
                request,
            } => {
                ensure!(
                    request.as_deref().is_none_or(command_id),
                    "Invalid command id"
                );
                ensure!(
                    self.ready() && !text.trim().is_empty() && text.len() <= 64 * 1024,
                    "Submission unavailable"
                );
                ensure!(
                    !require_idle
                        || self
                            .snapshot
                            .as_ref()
                            .is_some_and(|s| s.state == State::Idle),
                    "Submission requires idle"
                );
                let mut command = json!({"op":"submit","text":text,"require_idle":require_idle});
                if let Some(request) = request {
                    command["id"] = json!(request);
                }
                // A shared conversation's prompts start with their sender's
                // line; the session is named from what follows it.
                let naming = match naming {
                    None if vendetta_protocol::sharing::read_sender(&text).is_some() => Some(
                        Naming::From(vendetta_protocol::sharing::without_sender(&text).to_owned()),
                    ),
                    Some(Naming::From(from)) => Some(Naming::From(
                        vendetta_protocol::sharing::without_sender(&from).to_owned(),
                    )),
                    naming => naming,
                };
                match naming {
                    Some(Naming::None) => command["naming"] = json!("none"),
                    Some(Naming::From(from)) => {
                        ensure!(
                            !from.trim().is_empty() && from.len() <= 64 * 1024,
                            "Invalid naming text"
                        );
                        command["naming"] = json!({ "from": from });
                    }
                    None => {}
                }
                Ok(Some(command))
            }
            Operation::Answer {
                question_id,
                answers,
                cancel,
            } => {
                ensure!(self.fresh() && self.pending.is_none(), "Answer unavailable");
                let question = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.question.as_ref())
                    .context("Missing question")?;
                ensure!(question.id == question_id, "Stale question");
                ensure!(!cancel || answers.is_empty(), "Invalid cancellation");
                if !cancel {
                    question.validate_answers(&answers)?;
                }
                Ok(Some(
                    json!({"op":"answer","question_id":question_id,"answers":answers,"cancel":cancel}),
                ))
            }
            Operation::Interrupt { held, prompt } => {
                // The Mod repeats these guards and aborts only the main loop's turn.
                ensure!(
                    self.fresh()
                        && self.pending.is_none()
                        && self
                            .snapshot
                            .as_ref()
                            .is_some_and(|s| s.state == State::Running && s.question.is_none()),
                    "Interrupt unavailable"
                );
                ensure!(prompt.is_none() || held, "Only Send now names its prompt");
                let mut command = json!({"op":"interrupt"});
                if held {
                    command["held"] = json!(true);
                }
                if let Some(prompt) = prompt {
                    ensure!(
                        prompt.len() == 32 && prompt.bytes().all(|b| b.is_ascii_hexdigit()),
                        "Invalid prompt id"
                    );
                    command["prompt"] = json!(prompt);
                }
                Ok(Some(command))
            }
            Operation::Approve {
                approval_id,
                allow,
                words,
                always,
            } => {
                // The Mod repeats these guards against its own open dialog.
                ensure!(
                    self.fresh() && self.pending.is_none(),
                    "Approval unavailable"
                );
                let approval = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.approvals.iter().find(|open| open.id == approval_id))
                    .context("That permission dialog is not open")?;
                ensure!(!approval.terminal, "The terminal's approval");
                ensure!(
                    words.is_none() || (approval.plan.is_some() || approval.words) && !allow,
                    "Words it does not take"
                );
                ensure!(
                    !always || allow && approval.always.is_some(),
                    "No rule is offered"
                );
                let mut command = json!({"op":"approve","approval_id":approval_id,"allow":allow});
                if let Some(words) = words {
                    command["words"] = json!(words);
                }
                if always {
                    command["always"] = json!(true);
                }
                Ok(Some(command))
            }
            Operation::Withdraw { prompt } => {
                // The Mod takes it out only while it still holds it.
                ensure!(self.names_prompt(&prompt), "Withdraw unavailable");
                Ok(Some(json!({"op":"withdraw","prompt":prompt})))
            }
            Operation::Alone { prompt } => {
                ensure!(self.names_prompt(&prompt), "Typed message unavailable");
                Ok(Some(json!({"op":"alone","prompt":prompt})))
            }
            Operation::Type { text, request } => {
                // The Mod repeats these guards, and types only after Escape.
                ensure!(
                    self.ready()
                        && !text.trim().is_empty()
                        && text.len() <= 64 * 1024
                        && request.as_deref().is_none_or(command_id)
                        && self
                            .snapshot
                            .as_ref()
                            .is_some_and(|s| s.state == State::Idle),
                    "Typing unavailable"
                );
                let mut command = json!({"op":"type","text":text});
                if let Some(request) = request {
                    command["id"] = json!(request);
                }
                Ok(Some(command))
            }
        }
    }
}
