//! Bounded background worker threads for app requests, timers, tool details, and narration.
use super::super::*;
use super::{commands::waits, short_field};

/// Runs one request's `work` off the connection thread and answers that
/// connection alone with `{kind}_result`. An error marked
/// `vendetta_protocol_rt::Uncertain` reached the core with an unknown outcome:
/// it is reported as uncertain, never retried, and the control connection is
/// reopened for the next request.
pub(in super::super) fn spawn_request(
    shared: &Arc<Shared>,
    connection: u64,
    kind: &str,
    request: String,
    action: String,
    work: impl FnOnce(&Shared) -> Result<Value> + Send + 'static,
) -> Result<()> {
    spawn_request_as(shared, connection, None, kind, request, action, work)
}

/// [`spawn_request`] for a command `recorded` under its device and ID: its
/// reply is recorded too, and goes to each connection that sent it again.
pub(in super::super) fn spawn_request_as(
    shared: &Arc<Shared>,
    connection: u64,
    recorded: Option<(String, String)>,
    kind: &str,
    request: String,
    action: String,
    work: impl FnOnce(&Shared) -> Result<Value> + Send + 'static,
) -> Result<()> {
    let reply_type = format!("{kind}_result");
    let launches = waits(kind, &action);
    spawn_among(shared, launches, connection, move |worker| {
        let payload = request_reply(worker, reply_type, request, action, work);
        if let Some((device, id)) = recorded {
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
            let uncertain = error
                .downcast_ref::<vendetta_protocol_rt::Uncertain>()
                .is_some();
            if uncertain {
                forget_client(worker);
            }
            let (reason, message) = explain(&error);
            result.uncertain = Some(uncertain);
            result.reason = reason;
            result.message = Some(message);
        }
    }
    wire::tagged(&reply_type, &result)
}

/// A failure's `reason` and `message`: for a sandbox refusal its reason with
/// the worker's sentence as the message, else no reason.
pub(in super::super) fn explain(error: &anyhow::Error) -> (Option<wire::Refusal>, String) {
    let text = error.to_string();
    match wire::Refusal::parse(&text) {
        Some((reason, sentence)) => (Some(reason), sentence.to_owned()),
        None => (None, text),
    }
}

pub(in super::super) type Call = Box<dyn FnOnce(&Shared) -> Value + Send>;

/// Request calls: those running, at most [`MAX_CALLS`], and those waiting
/// their turn in order, at most [`MAX_WAITING`].
#[derive(Default)]
pub(in super::super) struct Calls {
    pub(in super::super) running: usize,
    pub(in super::super) waiting: VecDeque<(u64, Call)>,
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
/// alone with what it returns. A closed connection's queued calls never run.
pub(in super::super) fn spawn_reply(
    shared: &Arc<Shared>,
    connection: u64,
    work: impl FnOnce(&Shared) -> Value + Send + 'static,
) -> Result<()> {
    spawn_among(shared, false, connection, work)
}

/// [`spawn_reply`], among the `launches` or among the other calls.
fn spawn_among(
    shared: &Arc<Shared>,
    launches: bool,
    connection: u64,
    work: impl FnOnce(&Shared) -> Value + Send + 'static,
) -> Result<()> {
    let among = &shared.calls[usize::from(launches)];
    let mut calls = among.lock().unwrap_or_else(|p| p.into_inner());
    if calls.running >= MAX_CALLS {
        let mine = calls
            .waiting
            .iter()
            .filter(|(id, _)| *id == connection)
            .count();
        if calls.waiting.len() >= MAX_WAITING || mine >= MAX_WAITING_PER_CONNECTION {
            return Err(Busy.into());
        }
        calls.waiting.push_back((connection, Box::new(work)));
        return Ok(());
    }
    calls.running += 1;
    drop(calls);
    let worker = shared.clone();
    let first: Call = Box::new(work);
    let spawned = thread::Builder::new()
        .name("app-call".into())
        .spawn(move || run_calls(&worker, launches, connection, first));
    if spawned.is_err() {
        among.lock().unwrap_or_else(|p| p.into_inner()).running -= 1;
        bail!("Could not start the request");
    }
    Ok(())
}

/// Runs a call, then each waiting one in turn, until none waits.
fn run_calls(shared: &Shared, launches: bool, connection: u64, call: Call) {
    let mut next = Some((connection, call));
    while let Some((connection, call)) = next.take() {
        // A connection that closed while its call waited has nobody to answer.
        if shared.hub.lock().is_open(connection) {
            let payload = call(shared);
            // A call that answered on its own, in order with what follows, returns null.
            if !payload.is_null() {
                shared.hub.lock().reply(connection, payload);
            }
            shared.hub.changed.notify_all();
        }
        let mut calls = shared.calls[usize::from(launches)]
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        next = calls.waiting.pop_front();
        if next.is_none() {
            calls.running -= 1;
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
            Err(error) if vendetta_protocol_rt::uncertain(&error) => {
                forget_client(worker);
                Some(
                    "The cancel's outcome is unknown; check the timer before trying again."
                        .to_owned(),
                )
            }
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

/// Reads one tool call from its transcript on a thread of its own, among at
/// most [`MAX_TOOL_READS`] at once and [`MAX_TOOL_READS_PER_CONNECTION`] for
/// this connection, and answers that connection alone. Past either, refused
/// `busy`: the request ran nothing and may be asked again.
pub(in super::super) fn spawn_tool_detail(
    shared: &Arc<Shared>,
    connection: u64,
    request: String,
    topic: Option<String>,
    key: String,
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
                let detail = super::super::agents::tool_detail(&worker, topic.as_deref(), &key)
                    .ok()
                    .flatten();
                let payload = wire::tagged(
                    "tool_detail_result",
                    &wire::ToolDetailResult {
                        request,
                        topic,
                        key,
                        detail,
                    },
                );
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
                Err(error) => (None, Some(error.to_string())),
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
mod tool_read_tests {
    use super::*;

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
