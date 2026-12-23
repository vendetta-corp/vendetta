//! Service calls across workers (docs/protocol.md, "Calls across workers"):
//! `service_call` with `at` goes from a host to its sandboxes over their links,
//! or from the admin to a person's worker over theirs, and nowhere else: a
//! sandbox calls out to no one, and a person into no other person. The far
//! worker calls its own plugin as itself, on behalf of `host` or `admin`, and
//! only a method that declares that `remote`. A call is written once: a link
//! that ends after it is an uncertain error, never a retry.

use anyhow::{Context, Result, anyhow, ensure};
use serde_json::{Value, json};
use std::{
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::{
    At, Remote,
    services::{DEFAULT_DEADLINE, MAX_DEADLINE, MAX_PEOPLE_ARGS, ON_BEHALF_ADMIN, ON_BEHALF_HOST},
};

/// The link method the far worker serves.
pub const METHOD: &str = "remote_service_call";
/// Room for the link beyond the call's own deadline: the far worker ends
/// the call by then, so the link's wait is the last bound.
const LINK_SLACK: Duration = Duration::from_secs(5);
/// The largest `args` a call across workers carries: it fits either link's frame.
const MAX_ARGS: usize = MAX_PEOPLE_ARGS;

/// A call as the far worker reads it.
use vendetta_protocol::rpc::ui::RemoteServiceCall as Far;

/// How long the far worker may take: the caller's deadline, or the default,
/// within the longest any method declares.
fn wait(deadline: Option<Duration>) -> Duration {
    deadline.unwrap_or(DEFAULT_DEADLINE).min(MAX_DEADLINE)
}

/// Calls `service` `method` at `at`, from this worker. `Ok` is the plugin's
/// result, or for `sandboxes: "all"` `{results: [{sandbox, result|error}]}`.
pub fn call(
    at: &At,
    service: &str,
    method: &str,
    args: Value,
    deadline: Option<Duration>,
) -> Result<Value> {
    from_here(vendetta_base::settings::sandboxes::inside())?;
    ensure!(
        args.is_null() || args.is_object(),
        "service_call args are an object"
    );
    ensure!(
        serde_json::to_vec(&args)?.len() <= MAX_ARGS,
        "service_too_large: a call to another worker takes at most {MAX_ARGS} bytes of args"
    );
    let wait = wait(deadline);
    ensure!(!wait.is_zero(), "service_call deadline_ms must be positive");
    let params = json!({"service": service, "method": method, "args": args,
        "deadline_ms": wait.as_millis() as u64});
    match at {
        At::Sandbox(name) => sandbox(name, params, wait),
        At::Sandboxes(_) => Ok(every_sandbox(params, wait)),
        At::Person(name) => person(name, params, wait),
    }
}

/// A sandbox calls out to no one: its host calls into it, never the reverse
/// or sideways.
fn from_here(inside_a_sandbox: bool) -> Result<()> {
    ensure!(
        !inside_a_sandbox,
        "service_refused: a sandbox calls no other worker's services"
    );
    Ok(())
}

/// What a call's failure means to the caller: certain refusals as they are,
/// and one that may have run (its link ended or its wait ran out after it was
/// written, or the far worker says so) as uncertain.
fn outcome(target: &str, result: Result<Value>) -> Result<Value> {
    result.map_err(|error| {
        if vendetta_protocol_rt::uncertain(&error) {
            vendetta_protocol_rt::Uncertain(format!(
                "service_uncertain: {target}: {error:#}; it may have run, and was not resent"
            ))
            .into()
        } else {
            anyhow!("{error:#}")
        }
    })
}

fn sandbox_links() -> Result<std::sync::Arc<crate::people::sandboxes::link::Links>> {
    crate::people::sandboxes::link::links()
        .context("sandbox_unknown: this worker links no sandboxes")
}

fn sandbox(name: &str, params: Value, wait: Duration) -> Result<Value> {
    let link = sandbox_links()?
        .get_fresh(name)
        .with_context(|| format!("sandbox_unknown: no sandbox {name}"))?;
    outcome(name, settled_call(&link, params, wait))
}

/// The call, once the link has settled (`Link::settle`) within half the
/// wait; the far worker gets what is left of it.
fn settled_call(
    link: &crate::people::sandboxes::link::Link,
    mut params: Value,
    wait: Duration,
) -> Result<Value> {
    let started = Instant::now();
    link.settle(wait / 2);
    let left = wait.saturating_sub(started.elapsed()).max(wait / 2);
    params["deadline_ms"] = json!(left.as_millis() as u64);
    link.call(METHOD, params, left + LINK_SLACK)
}

/// Every linked sandbox at once, each answered or failed on its own.
fn every_sandbox(params: Value, wait: Duration) -> Value {
    let links = sandbox_links().map(|links| links.all()).unwrap_or_default();
    let results: Vec<Value> = thread::scope(|scope| {
        let calls: Vec<_> = links
            .iter()
            .map(|link| {
                let params = params.clone();
                vendetta_instance::scoped(scope, move || {
                    let name = &link.sandbox.name;
                    (name, outcome(name, settled_call(link, params, wait)))
                })
            })
            .collect();
        calls
            .into_iter()
            .map(|call| match call.join() {
                Ok((name, result)) => fanned(name, result),
                Err(_) => json!({"error": "service_failed: a sandbox's call panicked"}),
            })
            .collect()
    });
    json!({ "results": results })
}

fn fanned(sandbox: &str, result: Result<Value>) -> Value {
    match result {
        Ok(result) => json!({"sandbox": sandbox, "result": result}),
        Err(error) => json!({"sandbox": sandbox, "error": format!("{error:#}")}),
    }
}

fn person(name: &str, params: Value, wait: Duration) -> Result<Value> {
    let peers =
        crate::people::peers::peers().context("person_unknown: this worker has no people")?;
    ensure!(
        peers.directory().me.admin,
        "service_refused: only the admin calls a person's services"
    );
    let link = peers
        .links
        .get(name)
        .filter(|link| !link.person.lock().unwrap().admin)
        .with_context(|| format!("person_unknown: no person {name}"))?;
    outcome(name, link.call(&peers, METHOD, params, wait + LINK_SLACK))
}

/// The far side: a call from `from`, the host of this sandbox or the admin of
/// this person, as its link names it. Only a method declaring `from` runs, as
/// this worker's own call on its behalf, within the deadline it was given.
pub fn serve(from: Remote, params: Value, stop: &AtomicBool) -> Result<Value> {
    let call: Far = serde_json::from_value(params)?;
    vendetta_plugins::services::takes_remote(&call.service, &call.method, from)?;
    let on_behalf = match from {
        Remote::Host => ON_BEHALF_HOST,
        Remote::Admin => ON_BEHALF_ADMIN,
    };
    vendetta_plugins::services::call_as_worker(
        &call.service,
        &call.method,
        call.args,
        Some(on_behalf),
        Some(wait(Some(Duration::from_millis(call.deadline_ms)))),
        stop,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_read_as_the_protocol_names_them() {
        let at = |value: Value| serde_json::from_value::<At>(value);
        assert_eq!(
            at(json!({"sandbox": "web"})).unwrap(),
            At::Sandbox("web".into())
        );
        assert_eq!(
            at(json!({"sandboxes": "all"})).unwrap(),
            At::Sandboxes(vendetta_protocol::services::Every::All)
        );
        assert_eq!(
            at(json!({"person": "nora"})).unwrap(),
            At::Person("nora".into())
        );
        for bad in [
            json!({"sandboxes": "some"}),
            json!({"sandbox": "a", "person": "b"}),
            json!({"host": "x"}),
            json!("sandbox"),
        ] {
            assert!(at(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_far_call_is_bounded_and_strict() {
        assert_eq!(wait(None), DEFAULT_DEADLINE);
        assert_eq!(wait(Some(Duration::from_secs(5000))), MAX_DEADLINE);
        let far: Far = serde_json::from_value(
            json!({"service": "s", "method": "m", "args": {"a": 1}, "deadline_ms": 50}),
        )
        .unwrap();
        assert_eq!(far.args, json!({"a": 1}));
        assert!(
            serde_json::from_value::<Far>(
                json!({"service": "s", "method": "m", "deadline_ms": 1, "at": {"sandbox": "x"}})
            )
            .is_err(),
            "a far call carries no target of its own"
        );
    }

    #[test]
    fn a_link_ending_mid_call_is_uncertain_and_a_refusal_is_not() {
        let uncertain = outcome(
            "web",
            Err(vendetta_protocol_rt::Uncertain("The sandbox's link ended".into()).into()),
        )
        .unwrap_err();
        assert!(vendetta_protocol_rt::uncertain(&uncertain), "typed so");
        let uncertain = uncertain.to_string();
        assert!(
            uncertain.starts_with("service_uncertain: web"),
            "{uncertain}"
        );
        assert!(uncertain.contains("not resent"), "{uncertain}");
        let refused = outcome("web", Err(anyhow!("service_refused: no"))).unwrap_err();
        assert_eq!(refused.to_string(), "service_refused: no");
        assert_eq!(
            fanned("web", Ok(json!({"ok": true}))),
            json!({"sandbox": "web", "result": {"ok": true}})
        );
        assert_eq!(
            fanned("db", Err(anyhow!("sandbox_unreachable: db"))),
            json!({"sandbox": "db", "error": "sandbox_unreachable: db"})
        );
    }

    #[test]
    fn a_sandbox_calls_out_to_no_one() {
        let refused = from_here(true).unwrap_err();
        assert!(
            refused.to_string().contains("a sandbox calls no other"),
            "{refused}"
        );
        from_here(false).unwrap();
    }
}
