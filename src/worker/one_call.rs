//! One whole call between workers (`fleet_call`, [`FleetCall`]): how this
//! worker sends one, asked again under its request id when a link on its way
//! was cut, and what this worker makes of one that arrives.

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_base::link::{Link, Unsent, ask, link};
use vendetta_people::people::remote::{inner_handle, wait_time};
use vendetta_protocol::rpc::conversation::{Origin, OriginKind};
use vendetta_protocol::rpc::coordinator::{COORDINATOR_UNREACHABLE, FleetCall, WORKER_UNCERTAIN};
use vendetta_protocol_rt::{deadline, uncertain};

/// How long a call that was cut off is asked again for, within the time it has:
/// a worker that restarts links again by then. `VENDETTA_TEST_FLEET_REASK_MS`
/// in a test.
const REASK: Duration = Duration::from_secs(10);
/// How often it is asked while the link, or the worker's, is still down.
const AGAIN: Duration = Duration::from_millis(200);

/// Sends `call` once, and waits for its answer at most `within`.
pub(crate) fn send_once(link: &Arc<Link>, call: &FleetCall, within: Duration) -> Result<Value> {
    ask(link, "fleet_call", serde_json::to_value(call)?, within)
}

/// Sends `call` to the worker it names, which runs it as its owner's: the
/// caller's rights are this worker's to check first. A call that changes
/// something carries a request id: cut off on its way, it is asked again
/// under it, and the worker that ran it gives its first answer.
pub(crate) fn send(first: &Arc<Link>, mut call: FleetCall) -> Result<Value> {
    let within = wait_time(&call.method, &call.params);
    let began = Instant::now();
    if !crate::control::methods::changes_nothing(&call.method) {
        call.request_id = Some(vendetta_protocol_rt::process::uuid()?);
    }
    let error = match send_once(first, &call, within) {
        Err(error) if call.request_id.is_some() && cut_off(&error) => error,
        answer => return answer,
    };
    let until =
        (began + within).min(Instant::now() + vendetta_protocol::deadline("FLEET_REASK", REASK));
    loop {
        let left = deadline::within(until.saturating_duration_since(Instant::now()));
        if left <= AGAIN {
            return Err(error);
        }
        std::thread::sleep(AGAIN);
        let Some(link) = link() else { continue };
        match send_once(&link, &call, left - AGAIN) {
            Err(again) if !settles(&again) => {}
            answer => return answer,
        }
    }
}

/// Whether a call that ended with `error` may have run: this worker's link was
/// cut, or the other worker's, as the coordinator says.
fn cut_off(error: &anyhow::Error) -> bool {
    uncertain(error) || format!("{error:#}").starts_with(WORKER_UNCERTAIN)
}

/// Whether `error`, of a call asked again, is the answer of the worker that
/// runs it: not one from the way there, nor that the first ask still runs.
fn settles(error: &anyhow::Error) -> bool {
    let said = format!("{error:#}");
    let on_the_way = [
        COORDINATOR_UNREACHABLE,
        "coordinator_busy",
        "worker_unreachable",
    ];
    !cut_off(error)
        && !error.is::<Unsent>()
        && !on_the_way.iter().any(|code| said.starts_with(code))
        && !said.contains(crate::control::requests::STILL_RUNS)
}

/// The argument of `method` that holds words for an agent, which are written
/// as whoever speaks where they arrive.
fn words(method: &str) -> Option<&'static str> {
    match method {
        "send_message" | "send_image" => Some("text"),
        "create_agent" | "deliver_first" => Some("prompt"),
        _ => None,
    }
}

/// Whether `method` has words for an agent, so its call says who speaks.
pub(crate) fn speaks(method: &str) -> bool {
    words(method).is_some()
}

/// A call that came over the coordinator's link, or a refusal of any other's.
pub(crate) fn arrived(coordinator: bool, params: Value) -> Result<FleetCall> {
    ensure!(coordinator, "fleet_call is only the coordinator's");
    let call: FleetCall = serde_json::from_value(params)?;
    ensure!(
        call.worker.is_none() && !call.master,
        "fleet_call: the coordinator reads which worker it is for"
    );
    Ok(call)
}

/// `call`'s arguments as this worker takes them: the agent it names by this
/// connection's own handle, as `list` lists it, and its words as those of who
/// speaks. Words nobody signed are unconfirmed, never the owner's.
pub(crate) fn taken(
    call: FleetCall,
    list: impl FnMut(&str, Value) -> Result<Value>,
) -> Result<Value> {
    let FleetCall {
        method,
        mut params,
        key,
        history,
        origin,
        ..
    } = call;
    if let Some(key) = key
        && params.get("id").is_some()
    {
        params["id"] = json!(inner_handle(list, &key, history)?);
    }
    if let Some(field) = words(&method) {
        let origin = origin.unwrap_or_else(|| Origin::of(OriginKind::Unconfirmed, None));
        if method == "send_message" {
            params["origin"] = serde_json::to_value(origin)?;
        } else if let Some(text) = params[field].as_str().filter(|text| !text.is_empty()) {
            params[field] = vendetta_protocol::prompt_lines::written(&origin, text).into();
        }
    }
    Ok(params)
}
