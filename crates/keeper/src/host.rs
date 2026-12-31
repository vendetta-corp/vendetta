//! A session's state as the worker reads it: the record and its writing, and the worker's commands,
//! taken on the private socket and settled.

use super::reads::{Reads, stale};
use super::transport::{DeadlineReader, read_line, respond_external};
use super::wire::{
    External, Hit, Identity, MAX_OUTPUT_CHARS, Operation, Pending, Queued, Settlement, Snapshot,
    command_id,
};
use super::{
    BEAT, EXTERNAL_LIMIT, FRESH, IO_TIME, MAX_FATES, Observed, carried, first_session, nonce, peer,
    store, uid, without_shells, working,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use vendetta_harness::Reported;
use vendetta_harness::native::{
    self, Delivery, Known, Naming, NativeRecord, Running, StoredRow, Usage,
};
use vendetta_harness::status::{Background, BackgroundKind, HookRecord, MAX_BACKGROUND};
use vendetta_protocol::State;

/// What the record and its socket ask of the harness, whose own state for it the value holds. One
/// that has nothing to say of something leaves it out.
pub trait Harness: Default {
    /// How long a command may take to be settled; `slash`: a prompt that starts with `/`.
    fn command_time(command: &Value, slash: bool) -> Duration;
    /// The session is there though nothing was heard for a while.
    fn there(&self) -> bool {
        false
    }
    /// Its program waits for its organization's policy.
    fn policy_waits(&self) -> bool {
        false
    }
    /// The background shells that run under the program `root`, by task id.
    fn shells(_root: u32) -> Vec<(String, u32)> {
        Vec::new()
    }
    /// Reads on in its own records which work `session` left running in the background, and
    /// whether that changed; `turn`: a turn runs.
    fn look(&mut self, _session: &str, _turn: bool, _now_ms: i64) -> bool {
        false
    }
    /// The commands and watchers those say were left running.
    fn left(&self, _turn: bool) -> Vec<(String, BackgroundKind)> {
        Vec::new()
    }
    /// Whether they say that the work `id` is over.
    fn over(&self, _id: &str, _turn: bool) -> bool {
        false
    }
    /// When the usage limit `hit` resets, where known.
    fn resets_ms(_hit: &Hit, _usage: Option<&Usage>) -> Option<i64> {
        None
    }
    /// Whether the login it keeps changed since the program started at `process_start` read it.
    fn login_renewed(_process_start: &str) -> bool {
        false
    }
    /// Where a prompt sent into a running turn of `session` will show up as taken.
    fn queued(_session: &str) -> Option<Queued> {
        None
    }
    /// Whether it did.
    fn recorded(_queued: &Queued, _session: &str) -> bool {
        false
    }
    /// The configuration whose account the session's usage counts for.
    fn config() -> Option<PathBuf> {
        None
    }
    /// The model and effort the next prompt runs with.
    fn running(&self, _config: Option<&Path>) -> Option<Running> {
        None
    }
}

pub struct Host<H> {
    pub identity: Identity,
    /// The program runs without a terminal, under a keeper ([`super::keep`]).
    pub headless: bool,
    /// The first session this program had, over every helper of it
    /// (`NativeRecord::first_session`).
    pub first_session: String,
    /// The session keeps an older Mod than is installed (`NativeRecord::outdated`).
    pub outdated: bool,
    pub snapshot: Option<Snapshot>,
    pub healthy: Option<Instant>,
    pub pending: Option<Pending>,
    pub settled: Option<(String, String, Settlement)>,
    /// Who reads the reply as it is written.
    pub reads: Reads,
    pub reads_along: bool,
    pub hook: PathBuf,
    pub hook_inode: Option<(u64, u64)>,
    /// The record last written, its heartbeat left out, and when: a poll that
    /// changes only the heartbeat writes it again after [`BEAT`].
    pub written: Option<(Vec<u8>, Instant)>,
    /// The last write of the record failed, its failure noted once.
    pub unwritten: bool,
    /// The persisted observation and when it last changed.
    pub observed: Option<Observed>,
    /// The session, and the work other than shells last named there.
    pub working: (String, Vec<Background>),
    /// The session's slash commands, as the harness last sent them.
    pub commands: Option<Vec<Reported>>,
    /// The newest fates the harness reported of accepted prompts, by command id.
    pub deliveries: VecDeque<(String, Delivery)>,
    /// The sessions the program left for another, whose messages' fates are still asked for.
    pub left: VecDeque<String>,
    /// The newest accepted prompts the harness saw stored, by command id.
    pub rows: VecDeque<StoredRow>,
    /// The newest dialogs the harness saw the owner answer.
    pub dialog_ends: VecDeque<native::DialogEnd>,
    /// Whether each background shell serves, by task id ([`Host::judge_servers`]).
    pub serving: HashMap<String, vendetta_harness::serving::Judge>,
    /// The background shells running under the program now, by task id, sorted: work
    /// even when the harness does not name it, as one that was reloaded knows nothing
    /// of the turn that started it.
    pub shells: Vec<String>,
    /// The background work the record last named.
    pub background: Vec<Background>,
    /// What the harness itself keeps for it.
    pub own: H,
    /// When the model or effort last changed, or the context was compacted, as the record tells it.
    pub choice_ms: Option<i64>,
    /// The usage limit whose reset time was already worked out, and when it resets: kept until the
    /// limit clears so wall time passing the reset never drops `limit_resets_ms`.
    pub limit_resets: Option<(Hit, Option<i64>)>,
}

impl<H: Harness> Host<H> {
    /// A helper's of the program `identity` names, which keeps its record at `hook`; `prior` are the
    /// records earlier helpers of it left.
    pub fn new(identity: Identity, hook: PathBuf, prior: &[(PathBuf, bool)]) -> Result<Self> {
        let (root, start) = (identity.pid, identity.process_start.clone());
        let provider = identity.provider.clone();
        let observed = carried(prior, &provider, root, &start);
        Ok(Self {
            first_session: first_session(prior, &provider, root, &start)
                .unwrap_or_else(|| identity.session_id.clone()),
            identity,
            outdated: false,
            headless: false,
            snapshot: None,
            healthy: None,
            pending: None,
            settled: None,
            hook,
            hook_inode: None,
            written: None,
            unwritten: false,
            working: working(prior, &provider, root, &start),
            commands: None,
            deliveries: VecDeque::new(),
            left: VecDeque::new(),
            rows: VecDeque::new(),
            dialog_ends: VecDeque::new(),
            serving: HashMap::new(),
            shells: Vec::new(),
            background: Vec::new(),
            choice_ms: observed.as_ref().and_then(|was| was.choice_ms),
            limit_resets: None,
            own: H::default(),
            observed,
            reads: Reads::new(nonce()?),
            reads_along: false,
        })
    }
    /// The program named its conversation, which it has done only once it started.
    pub fn named(&mut self, session: &str) {
        if self.first_session.is_empty() {
            self.first_session = session.to_owned();
        }
        self.identity.session_id = session.to_owned();
    }
    pub fn fresh(&self) -> bool {
        self.own.there() || self.healthy.is_some_and(|at| at.elapsed() < FRESH)
    }
    /// Whether the harness can be asked about the prompt of command id `prompt` now.
    pub fn names_prompt(&self, prompt: &str) -> bool {
        self.fresh()
            && self.pending.is_none()
            && prompt.len() == 32
            && prompt
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }
    pub fn serve_reads(&mut self, now: Instant) {
        self.reads_along = self.reads.answer(now);
    }
    /// A read of the reply being written: answered as there is more of it.
    pub fn read_live(&mut self, request: External, mut stream: UnixStream) -> Result<()> {
        let mut response = self.response();
        let Operation::Live { after, wait_ms } = request.op else {
            bail!("Invalid live read");
        };
        if request.v != 1 || request.identity != self.identity {
            // By the identity it asked for, which is how it knows the answer for its own.
            response["identity"] = json!(request.identity);
            stale(&mut response);
        } else if !self.live() {
            response["supported"] = json!(false);
        } else {
            self.reads.wait(stream, response, after, wait_ms);
            return Ok(());
        }
        respond_external(&mut stream, &response);
        Ok(())
    }
    /// Whether the harness sends the reply's text: supposed until its first state says.
    pub fn live(&self) -> bool {
        self.snapshot.as_ref().is_none_or(|snapshot| snapshot.live)
    }
    pub fn ready(&self) -> bool {
        self.fresh()
            && self.pending.is_none()
            && self.snapshot.as_ref().is_some_and(|s| {
                s.can_submit
                    && s.question.is_none()
                    && matches!(s.state, State::Idle | State::Running)
            })
    }
    pub fn response(&self) -> Value {
        json!({"v":1,"identity":self.identity,"ok":true,"images_supported":false,"can_submit":self.ready()})
    }
    pub fn finish(
        &mut self,
        status: Settlement,
        delivery: Option<Delivery>,
        output: Option<String>,
    ) {
        if let Some(mut pending) = self.pending.take() {
            let mut response = json!({"v":1,"identity":{"provider":self.identity.provider,"pid":self.identity.pid,"process_start":self.identity.process_start,"session_id":pending.session_id},"ok":status == Settlement::Accepted,"images_supported":false,"can_submit":false});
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
                    Settlement::OtherTurn => "other_turn",
                    Settlement::ReadAndStopped => "read_and_stopped",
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
                        | Settlement::OtherTurn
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
    pub fn expire(&mut self) {
        let status = match &self.pending {
            Some(p)
                if p.dispatched
                    && p.queued
                        .as_ref()
                        .is_some_and(|q| H::recorded(q, &p.session_id)) =>
            {
                Settlement::Accepted
            }
            Some(p) if p.dispatched => Settlement::Uncertain,
            _ => Settlement::Rejected,
        };
        // Accepted by its row in the program's own queue, it waits there.
        self.finish(status, Some(Delivery::Waiting), None);
    }
    /// A fate the harness reported, kept for the worker to read; the newest 64.
    pub fn report(&mut self, id: String, state: Delivery) {
        self.deliveries.retain(|(known, _)| *known != id);
        if self.deliveries.len() >= MAX_FATES {
            self.deliveries.pop_front();
        }
        self.deliveries.push_back((id, state));
    }
    /// The program goes on in another session.
    pub fn enter(&mut self, session: String) {
        self.left.retain(|known| *known != session);
        let left = std::mem::replace(&mut self.identity.session_id, session);
        if self.left.len() >= MAX_FATES {
            self.left.pop_front();
        }
        self.left.push_back(left);
    }
    /// Whether `identity` is this program's in a session it left.
    fn was(&self, identity: &Identity) -> bool {
        let now = Identity {
            session_id: identity.session_id.clone(),
            ..self.identity.clone()
        };
        *identity == now && self.left.contains(&identity.session_id)
    }
    /// What became of the messages, and which row each is.
    fn tell_fates(&self, response: &mut Value) {
        response["deliveries"] = json!(
            self.deliveries
                .iter()
                .map(|(id, state)| json!({"id": id, "state": state}))
                .collect::<Vec<_>>()
        );
        response["rows"] = json!(self.rows);
    }
    pub fn invalidate(&mut self) {
        let status = if self.pending.as_ref().is_some_and(|p| p.dispatched) {
            Settlement::Uncertain
        } else {
            Settlement::Rejected
        };
        self.finish(status, None, None);
        self.snapshot = None;
        self.healthy = None;
    }
    /// Finds the session's background shells running under the program, and judges
    /// again which serve: those whose own command holds a listening TCP socket,
    /// steadily ([`vendetta_harness::serving`]). Reads on in the harness's records which
    /// jobs were left running. Whether any of it changed.
    pub fn judge_servers(&mut self, now: Instant) -> bool {
        let before = self.servers();
        let running: HashMap<String, u32> = H::shells(self.identity.pid)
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
        // Headless, the program itself lists what runs.
        let told = !self.headless && {
            let turn = !self.rests();
            let now = chrono::Utc::now().timestamp_millis();
            self.own.look(&self.identity.session_id, turn, now)
        };
        found || told || self.servers() != before
    }
    /// Whether no turn is at work.
    pub fn rests(&self) -> bool {
        (self.snapshot.as_ref())
            .is_none_or(|s| matches!(s.state, State::Idle | State::Limited | State::Unknown))
    }
    /// The background shells judged servers, sorted.
    pub fn servers(&self) -> Vec<String> {
        let mut servers: Vec<String> = self
            .serving
            .iter()
            .filter(|(_, judge)| judge.serving())
            .map(|(id, _)| id.clone())
            .collect();
        servers.sort();
        servers
    }
    pub fn persist(&mut self) -> Result<()> {
        self.write(false)
    }
    /// Writes the record; `replaced` as this helper exits on an upgrade, so
    /// the state the harness last reported stands until the next helper reports.
    pub fn write(&mut self, replaced: bool) -> Result<()> {
        let (state, mut background) = match self.snapshot.as_ref().filter(|_| self.fresh()) {
            Some(s) => (s.state, s.background.clone()),
            None => (State::Unknown, Vec::new()),
        };
        // While the harness can't say, what it last named still counts as working.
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
        // A server is judged here, never by the harness. Before a new keeper has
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
        // The harness names what the last turn's end left: which of it is over, and
        // what was left running since, its records say. A command runs as long as
        // its process does.
        if !self.headless {
            background.retain(|work| match work.kind {
                BackgroundKind::Shell if turn => self.shells.contains(&work.id),
                BackgroundKind::Shell | BackgroundKind::Monitor => !self.own.over(&work.id, turn),
                _ => true,
            });
            for (id, kind) in self.own.left(turn) {
                if kind != BackgroundKind::Shell || self.shells.contains(&id) {
                    add(&mut background, &id, kind);
                }
            }
        }
        // A turn that ended with nothing named still working: each background
        // shell running under the program is its work all the same, as one a
        // subagent started. While a subagent works, the list stands: its own
        // commands run there too.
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
                        let at = H::resets_ms(hit, usage);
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
        // it keeps changed since this process read it.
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
                login_renewed: H::login_renewed(&self.identity.process_start),
            });
        let waiting = state == State::Unknown && self.own.policy_waits();
        let rests = !question && matches!(state, State::Idle | State::Input);
        let snapshot = self.snapshot.as_ref().filter(|_| rests && self.fresh());
        let detail = match snapshot.and_then(|s| s.turn_error.as_deref()) {
            Some("") => native::FAILED.to_owned(),
            Some(cause) => format!("{} · {cause}", native::FAILED),
            None => native::detail(
                &self.identity.provider,
                match state {
                    State::Running => "running",
                    State::Idle => "idle",
                    State::Input => "input",
                    State::Approval => "approval",
                    State::Limited => "limited",
                    State::Unknown => "unknown",
                },
            ),
        };
        let now = chrono::Utc::now().timestamp_millis();
        // Heartbeats prove liveness only; activity time moves on observed changes,
        // a dialog the program opens in place of another one or an approval that opens
        // or closes beside another too, so the worker reads it (its listing is
        // otherwise the same). Unknown (a restarting helper or
        // a stale one) is no activity: it keeps the last known state's time, and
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
        // Told by the harness alone, and by each of its reports: one that is not there says nothing,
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
            provider: self.identity.provider.clone(),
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
            outdated: self.outdated,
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
                        &self.identity.provider,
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
                        &self.identity.provider,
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
    /// One command of the worker's, or a question.
    pub fn external(&mut self, stream: UnixStream) -> Result<()> {
        let (bytes, stream) = asked(stream)?;
        self.take(&bytes, stream)
    }
    /// The same, `bytes` read off `stream` already ([`asked`]).
    pub fn take(&mut self, bytes: &[u8], mut stream: UnixStream) -> Result<()> {
        let request: External = serde_json::from_slice(bytes)?;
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
                    .then(|| H::queued(&self.identity.session_id))
                    .flatten();
                // Running as this helper last heard, the turn may be over in
                // the harness by now, and the command then runs at once there too.
                let slash = submit
                    && command["text"]
                        .as_str()
                        .is_some_and(|text| text.trim_start().starts_with('/'));
                let time = H::command_time(&command, slash);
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
    pub fn operation(&self, request: External, response: &mut Value) -> Result<Option<Value>> {
        if request.v == 1 && matches!(request.op, Operation::Inspect) && self.was(&request.identity)
        {
            response["identity"] = json!(request.identity);
            response["can_submit"] = json!(false);
            response["live"] = json!(self.live());
            self.tell_fates(response);
            return Ok(None);
        }
        ensure!(
            request.v == 1 && request.identity == self.identity,
            "Stale interactive identity"
        );
        match request.op {
            Operation::Live { .. } => bail!("Invalid external route"),
            Operation::Inspect => {
                response["live"] = json!(self.live());
                self.tell_fates(response);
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
                // With the configuration it counts for: one account's
                // sessions share their limits.
                response["usage"] = json!(
                    self.snapshot
                        .as_ref()
                        .filter(|_| self.fresh())
                        .and_then(|s| s.usage.as_ref())
                );
                let config = H::config();
                response["running"] = json!(
                    self.snapshot
                        .as_ref()
                        .filter(|_| self.fresh())
                        .and_then(|_| self.own.running(config.as_deref()))
                );
                response["config"] = json!(config);
                Ok(None)
            }
            Operation::Commands => {
                // Only a live session's list for this session; reading runs nothing.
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
            Operation::Interrupt {
                held,
                prompt,
                turn,
                approval,
            } => {
                // The harness repeats these guards and aborts only the main loop's turn.
                let approval = approval && !held;
                ensure!(
                    self.fresh()
                        && self.pending.is_none()
                        && self.snapshot.as_ref().is_some_and(|s| {
                            (s.state == State::Running || s.state == State::Approval && approval)
                                && s.question.is_none()
                        }),
                    "Interrupt unavailable"
                );
                ensure!(prompt.is_none() || held, "Only Send now names its prompt");
                ensure!(turn.is_none() || !held, "Send now names no turn");
                let mut command = json!({"op":"interrupt"});
                if held {
                    command["held"] = json!(true);
                }
                if approval {
                    command["approval"] = json!(true);
                }
                if let Some(prompt) = prompt {
                    ensure!(
                        prompt.len() == 32 && prompt.bytes().all(|b| b.is_ascii_hexdigit()),
                        "Invalid prompt id"
                    );
                    command["prompt"] = json!(prompt);
                }
                if let Some(turn) = turn {
                    ensure!(command_id(&turn), "Invalid turn id");
                    command["turn"] = json!(turn);
                }
                Ok(Some(command))
            }
            Operation::Approve {
                approval_id,
                allow,
                words,
                always,
            } => {
                // The harness repeats these guards against its own open dialog.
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
                // The harness takes it out only while it still holds it.
                ensure!(self.names_prompt(&prompt), "Withdraw unavailable");
                Ok(Some(json!({"op":"withdraw","prompt":prompt})))
            }
            Operation::Alone { prompt } => {
                ensure!(self.names_prompt(&prompt), "Typed message unavailable");
                Ok(Some(json!({"op":"alone","prompt":prompt})))
            }
            Operation::Type { text, request } => {
                // The harness repeats these guards, and types only after Escape.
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

/// What the worker, a process of this user's, asks on `stream`.
pub fn asked(mut stream: UnixStream) -> Result<(Vec<u8>, UnixStream)> {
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
    Ok((bytes, stream))
}
