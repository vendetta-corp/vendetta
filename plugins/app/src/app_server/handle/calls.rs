//! Bounded background worker threads for app requests, timers, tool details, and narration.
use super::super::*;
use super::short_field;
use vendetta_protocol::{LOG_BUSY, rpc::coordinator::WORKER_UNCERTAIN};

/// Whose changes run one after another, in the order they were made: a
/// device's, or a part of them that nothing else of its depends on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct Lane {
    of: String,
    /// Those after it wait for it. One that takes long only waits for those before.
    holds: bool,
}

impl Lane {
    pub(in super::super) fn of(whose: impl Into<String>) -> Self {
        Self {
            of: whose.into(),
            holds: true,
        }
    }

    pub(in super::super) fn behind(whose: impl Into<String>) -> Self {
        Self {
            of: whose.into(),
            holds: false,
        }
    }
}

/// Runs one request's `work` off the connection thread and answers that
/// connection alone with `{kind}_result`. An error whose call may have run
/// ([`vendetta_protocol_rt::may_have_run`]) is reported as uncertain and never
/// retried. A change names its `lane`.
pub(in super::super) fn spawn_request(
    shared: &Arc<Shared>,
    connection: u64,
    lane: Option<Lane>,
    kind: &str,
    request: String,
    action: String,
    work: impl FnOnce(&Shared) -> Result<Value> + Send + 'static,
) -> Result<()> {
    let reply_type = format!("{kind}_result");
    let change = lane.is_some();
    spawn_in(shared, connection, lane, change, move |worker| {
        request_reply(worker, reply_type, request, action, work)
    })
}

/// A command kept under its device and ID, so the same one sent again has its result.
pub(in super::super) struct Recorded {
    pub(in super::super) device: String,
    pub(in super::super) id: String,
    pub(in super::super) lane: Option<Lane>,
}

/// [`spawn_request`] for a command `recorded`: its reply is recorded too, and
/// goes to each connection that sent it again.
pub(in super::super) fn spawn_request_as(
    shared: &Arc<Shared>,
    connection: u64,
    recorded: Option<Recorded>,
    kind: &str,
    request: String,
    action: String,
    work: impl FnOnce(&Shared) -> Result<Value> + Send + 'static,
) -> Result<()> {
    let reply_type = format!("{kind}_result");
    let lane = recorded.as_ref().and_then(|recorded| recorded.lane.clone());
    let change = recorded.is_some();
    spawn_in(shared, connection, lane, change, move |worker| {
        let payload = request_reply(worker, reply_type, request, action, work);
        if let Some(Recorded { device, id, .. }) = recorded {
            let mut state = worker.hub.lock();
            state.finish_command(&device, &id, &payload);
            drop(state);
            worker.hub.changed.notify_all();
        }
        payload
    })
}

fn request_reply(
    worker: &Shared,
    reply_type: String,
    request: String,
    action: String,
    work: impl FnOnce(&Shared) -> Result<Value>,
) -> Value {
    let mut result = wire::ActionResult {
        request,
        action,
        ..Default::default()
    };
    match work(worker) {
        Ok(value) => {
            result.ok = true;
            result.value = Some(value);
        }
        Err(error) => {
            let uncertain = vendetta_protocol_rt::may_have_run(&error);
            let (reason, message) = explain(&error);
            result.uncertain = Some(uncertain);
            result.reason = reason;
            result.message = Some(message);
        }
    }
    wire::tagged(&reply_type, &result)
}

/// A failure's `reason` and `message`: for a sandbox refusal its reason with
/// the worker's sentence as the message, else no reason. An unknown outcome is
/// told by its sentence alone.
pub(in super::super) fn explain(error: &anyhow::Error) -> (Option<wire::Refusal>, String) {
    let text = error.to_string();
    if let Some((WORKER_UNCERTAIN | LOG_BUSY, sentence)) = text.split_once(": ") {
        return (None, sentence.to_owned());
    }
    match wire::Refusal::parse(&text) {
        Some((reason, sentence)) => (Some(reason), sentence.to_owned()),
        None => (None, text),
    }
}

pub(in super::super) type Call = Box<dyn FnOnce(&Shared) -> Value + Send>;

struct Waiting {
    connection: u64,
    lane: Option<Lane>,
    /// The owner made it: it runs even once its connection closed.
    change: bool,
    call: Call,
}

/// Request calls: those running, at most [`MAX_CALLS`] and among them at most
/// [`MAX_CHANGES`] changes, and those waiting their turn in order, at most
/// [`MAX_WAITING`].
#[derive(Default)]
pub(in super::super) struct Calls {
    running: usize,
    changing: usize,
    waiting: VecDeque<Waiting>,
    /// The lanes with a call running that holds them.
    busy: HashSet<String>,
}

impl Calls {
    /// Whether `call` may run now, `earlier` waiting before it: there is a place for it, and none
    /// of its lane that it goes after runs or waits.
    fn may_run<'a>(&self, call: &Waiting, mut earlier: impl Iterator<Item = &'a Waiting>) -> bool {
        let holds = |lane: &Lane, waiting: &Waiting| {
            let before = waiting.lane.as_ref();
            before.is_some_and(|before| before.holds && before.of == lane.of)
        };
        self.running < MAX_CALLS
            && (!call.change || self.changing < MAX_CHANGES)
            && call.lane.as_ref().is_none_or(|lane| {
                !self.busy.contains(&lane.of) && !earlier.any(|waiting| holds(lane, waiting))
            })
    }

    fn begin(&mut self, call: &Waiting) {
        self.running += 1;
        self.changing += usize::from(call.change);
        if let Some(Lane { of, holds: true }) = &call.lane {
            self.busy.insert(of.clone());
        }
    }

    fn end(&mut self, lane: Option<&Lane>, change: bool) {
        self.running -= 1;
        self.changing -= usize::from(change);
        if let Some(Lane { of, holds: true }) = lane {
            self.busy.remove(of);
        }
    }

    /// Drops the reads of a closed `connection` that still wait: they have nobody to answer.
    pub(in super::super) fn close(&mut self, connection: u64) {
        self.waiting
            .retain(|waiting| waiting.change || waiting.connection != connection);
    }

    /// The first waiting call that may run now, begun.
    fn next(&mut self) -> Option<Waiting> {
        let mut places = self.waiting.iter().enumerate();
        let (place, _) =
            places.find(|(place, call)| self.may_run(call, self.waiting.iter().take(*place)))?;
        let next = self.waiting.remove(place)?;
        self.begin(&next);
        Some(next)
    }
}

/// Refused only when the queue is full: the request ran nothing, and a client
/// may ask again. Sent as an `error` with `code: "busy"`.
#[derive(Debug)]
pub(in super::super) struct Busy;

impl std::fmt::Display for Busy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Too many requests at once; try again shortly")
    }
}

impl std::error::Error for Busy {}

/// Runs `work` off the connection thread, among at most [`MAX_CALLS`] at
/// once, else after those queued before it, and answers that connection
/// alone with what it returns. A closed connection's queued reads never run.
pub(in super::super) fn spawn_reply(
    shared: &Arc<Shared>,
    connection: u64,
    work: impl FnOnce(&Shared) -> Value + Send + 'static,
) -> Result<()> {
    spawn_in(shared, connection, None, false, work)
}

/// [`spawn_reply`], after the calls of the same `lane` made before it; a
/// `change` runs whoever still listens.
pub(in super::super) fn spawn_in(
    shared: &Arc<Shared>,
    connection: u64,
    lane: Option<Lane>,
    change: bool,
    work: impl FnOnce(&Shared) -> Value + Send + 'static,
) -> Result<()> {
    let waiting = Waiting {
        connection,
        lane,
        change,
        call: Box::new(work),
    };
    let mut calls = shared.calls.lock().unwrap_or_else(|p| p.into_inner());
    if !calls.may_run(&waiting, calls.waiting.iter()) {
        let mine = calls
            .waiting
            .iter()
            .filter(|waiting| waiting.connection == connection)
            .count();
        if calls.waiting.len() >= MAX_WAITING || mine >= MAX_WAITING_PER_CONNECTION {
            return Err(Busy.into());
        }
        calls.waiting.push_back(waiting);
        return Ok(());
    }
    calls.begin(&waiting);
    if let Err(waiting) = start(shared, waiting) {
        calls.end(waiting.lane.as_ref(), change);
        bail!("Could not start the request");
    }
    Ok(())
}

/// Runs `call`, which has begun, on a thread of its own; back where there is none to be had.
fn start(shared: &Arc<Shared>, call: Waiting) -> Result<(), Waiting> {
    let worker = shared.clone();
    let (give, given) = std::sync::mpsc::sync_channel(1);
    let spawned = thread::Builder::new()
        .name("app-call".into())
        .spawn(move || {
            if let Ok(call) = given.recv() {
                run_calls(&worker, call);
            }
        });
    match spawned {
        Ok(_) => give.send(call).map_err(|unsent| unsent.0),
        Err(_) => Err(call),
    }
}

/// Runs a call, then a waiting one in turn, until none may run. As one ends, every other that
/// may run now starts beside it: several can have waited for that one alone.
fn run_calls(shared: &Arc<Shared>, first: Waiting) {
    let mut next = Some(first);
    while let Some(Waiting {
        connection,
        lane,
        change,
        call,
    }) = next.take()
    {
        // A read whose connection closed while it waited has nobody to answer.
        if change || shared.hub.lock().is_open(connection) {
            let payload = call(shared);
            // A call that answered on its own, in order with what follows, returns null.
            if !payload.is_null() {
                shared.hub.lock().reply(connection, payload);
            }
            shared.hub.changed.notify_all();
        }
        let mut calls = shared.calls.lock().unwrap_or_else(|p| p.into_inner());
        calls.end(lane.as_ref(), change);
        next = calls.next();
        while let Some(more) = calls.next() {
            if let Err(more) = start(shared, more) {
                // First in turn when the next call ends.
                calls.end(more.lane.as_ref(), more.change);
                calls.waiting.push_front(more);
                break;
            }
        }
    }
}

/// The owner cancels a running timer the chat shows: the worker cancels its
/// alert, and the chat's `edit` follows from the router. One that rang or was
/// cancelled is refused, as is one not shown in the chat a request names.
pub(in super::super) fn cancel_timer(
    shared: &Arc<Shared>,
    connection: u64,
    timer: wire::TimerRequest,
) -> Result<()> {
    let request = short_field(timer.request.as_deref(), "Missing request ID")?.to_owned();
    let result = |request: &str, message: Option<String>| {
        wire::tagged(
            "timer_result",
            &wire::TimerResult {
                request: request.to_owned(),
                ok: message.is_none(),
                message,
            },
        )
    };
    let refuse = |message: String| {
        shared
            .hub
            .lock()
            .reply(connection, result(&request, Some(message)));
        shared.hub.changed.notify_all();
        Ok(())
    };
    if timer.action.as_deref() != Some("cancel") {
        return refuse("Unsupported timer action".into());
    }
    let Some(id) = timer.id.as_deref().and_then(|id| id.parse::<u64>().ok()) else {
        return refuse("Invalid timer".into());
    };
    let shown = shared.hub.lock().timer(id);
    let chat = timer.topic.map(Some);
    match shown {
        Some((topic, _, _)) if chat.as_ref().is_some_and(|chat| *chat != topic) => {
            return refuse("That timer is not in this chat".into());
        }
        Some((_, _, wire::TimerState::Running)) => {}
        Some((_, _, wire::TimerState::Done)) => return refuse("That timer already rang".into()),
        Some((_, _, wire::TimerState::Cancelled)) => {
            return refuse("That timer was already cancelled".into());
        }
        None => return refuse("That timer is not in any chat".into()),
    }
    let answer = request.clone();
    spawn_reply(shared, connection, move |worker| {
        let message = match client(worker)
            .and_then(|client| client.call_timeout("cancel_alert", json!({"id": id}), CALL_TIMEOUT))
        {
            Ok(_) => None,
            Err(error) if vendetta_protocol_rt::uncertain(&error) => Some(
                "The cancel's outcome is unknown; check the timer before trying again.".to_owned(),
            ),
            Err(error) => Some(error.to_string()),
        };
        result(&answer, message)
    })
}

/// The tool calls being read, by connection.
#[derive(Default)]
pub(in super::super) struct ToolReads(Mutex<std::collections::HashMap<u64, usize>>);

impl ToolReads {
    /// Counts one more read for `connection`, or false when it or all
    /// connections have as many as they may.
    pub(in super::super) fn take(&self, connection: u64) -> bool {
        let mut reads = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if reads.values().sum::<usize>() >= MAX_TOOL_READS
            || reads.get(&connection).copied().unwrap_or(0) >= MAX_TOOL_READS_PER_CONNECTION
        {
            return false;
        }
        *reads.entry(connection).or_default() += 1;
        true
    }

    pub(in super::super) fn release(&self, connection: u64) {
        let mut reads = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(count) = reads.get_mut(&connection) {
            *count -= 1;
            if *count == 0 {
                reads.remove(&connection);
            }
        }
    }
}

/// Reads what an agent did or runs, a tool call or its background jobs, on a
/// thread of its own, among at most [`MAX_TOOL_READS`] at once and
/// [`MAX_TOOL_READS_PER_CONNECTION`] for this connection, and answers that
/// connection alone. Past either, refused `busy`: the request ran nothing and
/// may be asked again.
fn spawn_read(
    shared: &Arc<Shared>,
    connection: u64,
    read: impl FnOnce(&Shared) -> Value + Send + 'static,
) -> Result<()> {
    if !shared.tool_reads.take(connection) {
        return Err(Busy.into());
    }
    let release = move |worker: &Shared| worker.tool_reads.release(connection);
    let worker = shared.clone();
    let spawned = thread::Builder::new()
        .name("app-tool-detail".into())
        .spawn(move || {
            // A connection that closed while it waited has nobody to answer.
            if worker.hub.lock().is_open(connection) {
                let payload = read(&worker);
                worker.hub.lock().reply(connection, payload);
                worker.hub.changed.notify_all();
            }
            release(&worker);
        });
    if spawned.is_err() {
        release(shared);
        bail!("Could not start the request");
    }
    Ok(())
}

/// Reads one tool call from its transcript.
pub(in super::super) fn spawn_tool_detail(
    shared: &Arc<Shared>,
    connection: u64,
    request: String,
    topic: Option<String>,
    key: String,
) -> Result<()> {
    spawn_read(shared, connection, move |worker| {
        let detail = super::super::agents::tool_detail(worker, topic.as_deref(), &key)
            .ok()
            .flatten();
        wire::tagged(
            "tool_detail_result",
            &wire::ToolDetailResult {
                request,
                topic,
                key,
                detail,
            },
        )
    })
}

/// Reads an agent's background jobs, one of them in full; a read that failed
/// is refused as any request is.
pub(in super::super) fn spawn_agent_jobs(
    shared: &Arc<Shared>,
    connection: u64,
    asked: wire::AgentJobsRequest,
) -> Result<()> {
    spawn_read(shared, connection, move |worker| {
        let wire::AgentJobsRequest {
            request,
            topic,
            job,
        } = asked;
        match super::super::agents::agent_jobs(worker, topic.as_deref(), job) {
            Ok(jobs) => wire::tagged(
                "agent_jobs_result",
                &wire::AgentJobsResult {
                    request,
                    topic,
                    jobs,
                },
            ),
            Err(error) => super::refused("agent_jobs", request.into(), &error),
        }
    })
}

/// Reads text aloud with the configured voice service, off the connection
/// thread, and answers that connection alone with each piece's audio as it
/// is ready; a closed connection ends the reading.
pub(in super::super) fn spawn_narration(
    shared: &Arc<Shared>,
    narrator: Arc<crate::narration::Narrator>,
    connection: u64,
    request: String,
    text: String,
) -> Result<()> {
    if shared.narrations.fetch_add(1, Ordering::AcqRel) >= MAX_NARRATIONS {
        shared.narrations.fetch_sub(1, Ordering::AcqRel);
        return Err(Busy.into());
    }
    let worker = shared.clone();
    let spawned = thread::Builder::new()
        .name("app-narration".into())
        .spawn(move || {
            let mut parts = 0;
            let result = narrator.narrate(&text, &worker.stop, &mut |audio, length| {
                let part = wire::tagged(
                    "narration_part",
                    &wire::NarrationPart {
                        request: request.clone(),
                        index: parts,
                        mime: audio.mime.to_string(),
                        data: STANDARD.encode(&audio.bytes),
                        length: (length * 10.0).round() / 10.0,
                    },
                );
                ensure!(worker.hub.lock().reply(connection, part), "The app left");
                worker.hub.changed.notify_all();
                parts += 1;
                Ok(())
            });
            let (parts, message) = match result {
                Ok(()) => (Some(parts), None),
                Err(error) => {
                    eprintln!("Narration failed: {error:#}");
                    (None, Some(error.to_string()))
                }
            };
            let payload = wire::tagged(
                "narration_result",
                &wire::NarrationResult {
                    ok: message.is_none(),
                    request,
                    parts,
                    message,
                },
            );
            worker.hub.lock().reply(connection, payload);
            worker.hub.changed.notify_all();
            worker.narrations.fetch_sub(1, Ordering::AcqRel);
        });
    if spawned.is_err() {
        shared.narrations.fetch_sub(1, Ordering::AcqRel);
        bail!("Could not start the request");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whatever keeps an earlier change of a device waiting, one made later does not go first.
    #[test]
    fn a_change_waits_behind_those_of_its_lane_that_still_wait() {
        let change = |lane: Lane| Waiting {
            connection: 1,
            lane: Some(lane),
            change: true,
            call: Box::new(|_| Value::Null),
        };
        let mut calls = Calls::default();
        calls.waiting.push_back(change(Lane::behind("phone")));
        calls.waiting.push_back(change(Lane::of("phone")));
        let may_run =
            |calls: &Calls, lane: Lane| calls.may_run(&change(lane), calls.waiting.iter());
        assert!(!may_run(&calls, Lane::of("phone")));
        assert!(!may_run(&calls, Lane::behind("phone")));
        assert!(may_run(&calls, Lane::of("tablet")));

        // Those that wait may: the run holds up none, and each other one holds up the next.
        calls.waiting.push_back(change(Lane::of("phone")));
        let begun = |calls: &mut Calls| calls.next().map(|call| call.lane.unwrap().holds);
        assert_eq!(begun(&mut calls), Some(false));
        assert_eq!(begun(&mut calls), Some(true));
        assert_eq!(begun(&mut calls), None);
        assert_eq!((calls.running, calls.waiting.len()), (2, 1));
    }

    #[test]
    fn a_burst_of_tool_reads_is_held_to_a_few_at_once() {
        let reads = ToolReads::default();
        // One connection holds two, and a third waits for one to finish.
        assert!(reads.take(1) && reads.take(1));
        assert!(!reads.take(1), "a connection's third read ran");
        // Another connection takes the last of all, and then none does.
        assert!(reads.take(2));
        assert!(!reads.take(3), "more than {MAX_TOOL_READS} reads at once");
        reads.release(1);
        assert!(reads.take(3));
        assert!(!reads.take(1));
        for connection in [1, 2, 3] {
            reads.release(connection);
        }
        assert!(reads.take(1), "released reads were not counted back");
    }
}
