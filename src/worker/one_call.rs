//! One whole call between workers (`fleet_call`, [`FleetCall`]): how this
//! worker sends one, asked again under its request id when a link on its way
//! was cut, and what this worker makes of one that arrives.

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_base::link::{
    Link, ask, link,
    settled::{cut_off, settles, still_runs},
};
use vendetta_people::people::remote::{inner_handle, wait_time};
use vendetta_protocol::rpc::conversation::{Origin, OriginKind};
use vendetta_protocol::rpc::coordinator::{CALLS_PROTOCOL, COORDINATOR_UNREACHABLE, FleetCall};
use vendetta_protocol_rt::deadline;

/// How long a call that was cut off is asked again for while nothing answers,
/// within the time it has: a worker that restarts links again by then.
/// `VENDETTA_TEST_FLEET_REASK_MS` in a test.
const REASK: Duration = Duration::from_secs(10);
/// How often it is asked while the link, or the worker's, is still down.
const AGAIN: Duration = Duration::from_millis(200);

/// Sends `call` once, and waits for its answer at most `within`. A coordinator
/// that speaks a link protocol older than whole calls is asked nothing.
pub(crate) fn send_once(link: &Arc<Link>, call: &FleetCall, within: Duration) -> Result<Value> {
    ensure!(
        link.protocol() >= CALLS_PROTOCOL,
        "{COORDINATOR_UNREACHABLE}: the coordinator needs the update"
    );
    ask(link, "fleet_call", serde_json::to_value(call)?, within)
}

/// Sends `call` to the worker it names, which runs it as its owner's: the
/// caller's rights are this worker's to check first. A call that changes
/// something carries a request id: cut off on its way, it is asked again
/// under it, and the worker that ran it gives its first answer.
pub(crate) fn send(first: &Arc<Link>, mut call: FleetCall) -> Result<Value> {
    let within = wait_time(&call.method, &call.params);
    let end = Instant::now() + deadline::within(within);
    if !crate::control::methods::changes_nothing(&call.method) {
        call.request_id = Some(vendetta_protocol_rt::process::uuid()?);
    }
    let error = match send_once(first, &call, within) {
        Err(error) if call.request_id.is_some() && cut_off(&error) => error,
        answer => return answer,
    };
    let reask = vendetta_protocol::deadline("FLEET_REASK", REASK);
    let mut until = Instant::now() + reask;
    loop {
        std::thread::sleep(AGAIN);
        let now = Instant::now();
        if now >= end.min(until) {
            return Err(error);
        }
        let Some(link) = link() else { continue };
        match send_once(&link, &call, end - now) {
            Err(again) if !settles(&again) => {
                // Reached, and it runs there: its answer is worth the wait.
                if still_runs(&again) {
                    until = Instant::now() + reask;
                }
            }
            answer => return answer,
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_coordinators_link_brings_a_whole_call_and_names_no_worker() {
        let call = json!({"method": "close_agent", "params": {}, "key": "k"});
        assert!(arrived(true, call.clone()).is_ok());
        let refused = arrived(false, call).unwrap_err().to_string();
        assert!(refused.contains("only the coordinator's"), "{refused}");
        let elsewhere = json!({"method": "jobs", "worker": "other"});
        assert!(arrived(true, elsewhere).is_err());
    }

    /// It is updated first, and the caller hears so.
    #[test]
    fn a_coordinator_older_than_whole_calls_is_sent_none() {
        let accept = Box::new(|| anyhow::bail!("not asked"));
        let (link, _lines) = Link::new(vendetta_link::Side::Dialer, accept, Box::new(|_| {}));
        link.agreed(CALLS_PROTOCOL - 1);
        let call = FleetCall {
            method: "send_message".into(),
            params: json!({"id": "", "text": "hello"}),
            ..Default::default()
        };
        let refused = send(&link, call).unwrap_err().to_string();
        assert!(
            refused.contains("the coordinator needs the update"),
            "{refused}"
        );
        assert!(!link.has_queued());
    }

    #[test]
    fn words_nobody_signed_are_unconfirmed() {
        let list = |_: &str, _: Value| -> Result<Value> { unreachable!("no agent is named") };
        let call = |method: &str, params| FleetCall {
            method: method.into(),
            params,
            ..Default::default()
        };
        let claims = json!({"text": "hi", "origin": {"kind": "owner"}});
        let sent = taken(call("send_message", claims), list).unwrap();
        assert_eq!(sent["origin"]["kind"], "unconfirmed");
        let line = vendetta_protocol::prompt_lines::Own::TeamUpdate.line();
        for (method, field) in [("create_agent", "prompt"), ("send_image", "text")] {
            let taken = taken(call(method, json!({field: line})), list).unwrap();
            assert_eq!(taken[field], format!("> {line}"), "{method}");
        }
    }
}
