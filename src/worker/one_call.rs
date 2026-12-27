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
use vendetta_protocol::WORKER_STARTING;
use vendetta_protocol::rpc::conversation::{Origin, OriginKind};
use vendetta_protocol::rpc::coordinator::{
    CALLS_PROTOCOL, COORDINATOR_UNREACHABLE, FleetCall, WORKER_REMOVED, WORKER_UNCERTAIN,
};
use vendetta_protocol_rt::{deadline, uncertain};

/// How long a call that was cut off is asked again for while nothing answers,
/// within the time it has: a worker that restarts links again by then.
/// `VENDETTA_TEST_FLEET_REASK_MS` in a test.
const REASK: Duration = Duration::from_secs(10);
/// How often it is asked while the link, or the worker's, is still down.
const AGAIN: Duration = Duration::from_millis(200);
/// How long a call waits for the agent it names to run again, its process gone:
/// a restart's next one takes a moment. `VENDETTA_TEST_RUNS_AGAIN_MS` in a test.
const RUNS_AGAIN: Duration = Duration::from_secs(3);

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

/// Whether a call that ended with `error` may have run: this worker's link was
/// cut, or the other worker's, as the coordinator says.
pub(crate) fn cut_off(error: &anyhow::Error) -> bool {
    uncertain(error) || format!("{error:#}").starts_with(WORKER_UNCERTAIN)
}

/// Whether `error`, of a call asked again, is the answer of the worker that
/// runs it, or that there is no such worker any more: not another from the way
/// there, nor that the first ask still runs.
pub(crate) fn settles(error: &anyhow::Error) -> bool {
    let said = format!("{error:#}");
    if said.starts_with(WORKER_REMOVED) {
        return true;
    }
    let on_the_way = [
        COORDINATOR_UNREACHABLE,
        "coordinator_busy",
        "worker_unreachable",
        WORKER_STARTING,
    ];
    !cut_off(error)
        && !error.is::<Unsent>()
        && !on_the_way.iter().any(|code| said.starts_with(code))
        && !still_runs(error)
}

/// Whether the worker asked again says that the first ask runs there.
pub(crate) fn still_runs(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains(crate::control::requests::STILL_RUNS)
}

/// The argument of `method` that holds words for an agent, which are written
/// as whoever speaks where they arrive.
pub(crate) fn words(method: &str) -> Option<&'static str> {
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

/// The argument a call carries that is made for one who is not the owner: the
/// worker that runs it holds it to what an agent of its own may.
const FOR_AGENT: &str = "for_agent";

/// [`send`] for one who is not the owner on this worker.
pub(crate) fn send_for_agent(link: &Arc<Link>, mut call: FleetCall) -> Result<Value> {
    call.params[FOR_AGENT] = json!(true);
    send(link, call).map_err(|error| {
        let old = format!("{error:#}").contains(&format!("unknown field `{FOR_AGENT}`"));
        match old {
            true => anyhow::anyhow!("worker_unsupported: that computer needs the update"),
            false => error,
        }
    })
}

/// Takes from an arrived call's arguments whether it is for one who is not the
/// owner.
pub(crate) fn for_agent(params: &mut Value) -> bool {
    let said = params
        .as_object_mut()
        .and_then(|args| args.remove(FOR_AGENT));
    said == Some(json!(true))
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

/// Whether the process `key` names has exited: a listing may name it a moment
/// longer. Of a sandbox's, which `/proc` here does not describe, never.
fn ended(key: &str) -> bool {
    vendetta_protocol::process_identity(key).is_some_and(|(boot, _, pid, start)| {
        boot != vendetta_ui_common::process::boot_id()
            || vendetta_agents::agents::history::process_exited(pid, start)
    })
}

/// The handle of the one agent in `listing` that runs `conversation` now, or
/// `Err` while none does; `None` when several do.
fn running(listing: &Value, conversation: &str) -> Result<Option<String>, ()> {
    let mut runs = (listing["agents"].as_array().into_iter().flatten()).filter(|agent| {
        agent["conversation_key"] == conversation
            && !agent["process_key"].as_str().is_some_and(ended)
    });
    match (runs.next(), runs.next()) {
        (None, _) => Err(()),
        (Some(agent), None) => Ok(agent["id"].as_str().map(str::to_owned)),
        _ => Ok(None),
    }
}

/// The handle of the agent that runs now what the ended process `key` ran
/// last: the asking worker's list can be older than a restart, wherever that
/// was made, and only this one knows. While none does, a call that `waits` is
/// held up to [`RUNS_AGAIN`]; a read, which others there wait behind, looks once.
fn runs_now(
    list: &mut impl FnMut(&str, Value) -> Result<Value>,
    key: &str,
    waits: bool,
) -> Result<Option<String>> {
    let Some(conversation) = vendetta_agents::agents::history::last_conversation(key) else {
        return Ok(None);
    };
    let until = Instant::now() + vendetta_protocol::deadline("RUNS_AGAIN", RUNS_AGAIN);
    loop {
        match running(&list("list_agents", json!({}))?, &conversation) {
            Ok(found) => return Ok(found),
            Err(()) if waits && Instant::now() < until => std::thread::sleep(AGAIN),
            Err(()) => return Ok(None),
        }
    }
}

/// `call`'s arguments as this worker takes them: the agent it names by this
/// connection's own handle, as `list` lists it, and its words as those of who
/// speaks. Words nobody signed are unconfirmed, never the owner's.
pub(crate) fn taken(
    call: FleetCall,
    mut list: impl FnMut(&str, Value) -> Result<Value>,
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
        // Asked again with the old key, a restart would stop the new process.
        let follows = !history && method != "restart_agent";
        let waits = !crate::control::methods::changes_nothing(&method);
        let now = if follows && ended(&key) {
            runs_now(&mut list, &key, waits)?
        } else {
            None
        };
        params["id"] = json!(match now {
            Some(id) => id,
            None => inner_handle(&mut list, &key, history)?,
        });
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
    fn only_the_answer_of_the_worker_that_ran_it_settles_a_call_asked_again() {
        let said = |text: &str| anyhow::anyhow!("{text}");
        for on_the_way in [
            "worker_uncertain: the link ended; it may have run",
            "worker_unreachable: b is not linked to the coordinator now",
            "coordinator_unreachable: the link is down",
            "close_agent under request_id 1 is still running; ask again under the same ID for its result",
        ] {
            assert!(!settles(&said(on_the_way)), "{on_the_way}");
        }
        assert!(settles(&said(WORKER_REMOVED)));
        assert!(settles(&said(
            "Agent closed or restarted; refresh list_agents"
        )));
        assert!(settles(&said(
            "close_agent is uncertain: it ran at most once"
        )));
    }

    /// A listing can be older than an exit.
    #[test]
    fn a_process_that_ended_runs_nothing_though_it_is_listed() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let start = vendetta_agents::agents::discovery::process_start(child.id());
        child.wait().unwrap();
        let boot = vendetta_ui_common::process::boot_id();
        let own = std::process::id();
        let own_start = vendetta_agents::agents::discovery::process_start(own);
        let agent = |id: &str, pid, start: &str| {
            let key = vendetta_protocol::process_key(boot, "claude", pid, start);
            json!({"id": id, "conversation_key": "c", "process_key": key})
        };
        let (dead, alive) = (
            agent("dead", child.id(), &start),
            agent("now", own, &own_start),
        );
        assert_eq!(running(&json!({"agents": [dead]}), "c"), Err(()));
        let both = json!({"agents": [dead, alive]});
        assert_eq!(running(&both, "c"), Ok(Some("now".into())));
        assert_eq!(running(&both, "other"), Err(()));
        let twice = json!({"agents": [alive, alive]});
        assert_eq!(running(&twice, "c"), Ok(None));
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
