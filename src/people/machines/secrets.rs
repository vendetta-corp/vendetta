//! Secrets for a machine's agents (docs/protocol.md, "Machines and people"):
//! inside a machine, its worker hands every `secret_*` call to its host as a
//! `host_call`; the host decides for the agent's machine-wrapped key, its
//! project the container project, and answers values over the link into the
//! command that asked. The machine holds no vault and decides nothing; the
//! host trusts nothing it says but which of its own agents asks.

use super::host_calls;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Duration,
};
use vendetta_protocol::secrets::{
    DEFAULT_WAIT_MS, MAX_WAIT_MS, SECRET_GRANTS, SECRET_REQUEST, SECRET_REVEAL, SECRET_REVOKE,
    SECRET_SAVE, SECRET_SEARCH, SECRET_STATUS,
};

/// What a machine's agents call; the owner's methods and `secret_config`
/// never cross: nothing in a machine is the owner.
const AGENT_METHODS: [&str; 7] = [
    SECRET_STATUS,
    SECRET_SEARCH,
    SECRET_REQUEST,
    SECRET_REVEAL,
    SECRET_SAVE,
    SECRET_GRANTS,
    SECRET_REVOKE,
];
/// A call's JSON at most: a save's eight 16 KiB values, escaped, with room.
const MAX_PAYLOAD: usize = 1024 * 1024;
/// Secret calls waiting on the host at once, so plugin commands still fit
/// among the host's calls.
const MAX_WAITING: usize = 16;
/// Room beyond the owner's wait for the host's own work and the link.
const SLACK: Duration = host_calls::WAIT;

static WAITING: AtomicUsize = AtomicUsize::new(0);

/// Whether this worker hands `method` to its host: every secret method,
/// inside a machine.
pub fn forwards(method: &str) -> bool {
    method.starts_with("secret_") && super::inside::inside()
}

/// How long the machine waits for its host's answer: the owner's wait the
/// call names (90 s by default, at most 10 minutes), and room.
fn wait_of(method: &str, params: &Value) -> Duration {
    let owner = match method {
        SECRET_REQUEST | SECRET_REVEAL | SECRET_SAVE => params["wait_ms"]
            .as_u64()
            .unwrap_or(DEFAULT_WAIT_MS)
            .min(MAX_WAIT_MS),
        _ => 0,
    };
    Duration::from_millis(owner) + SLACK
}

struct Waiting;

impl Waiting {
    fn take() -> Option<Self> {
        WAITING
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_WAITING).then_some(n + 1)
            })
            .ok()
            .map(|_| Self)
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        WAITING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// What the machine hands its host: the method, its arguments, and the agent
/// that asks, as this machine's worker found it.
fn payload(method: &str, params: Value, caller: &Value) -> Result<Value> {
    ensure!(
        AGENT_METHODS.contains(&method),
        "secrets_denied: inside a machine only its agents ask for secrets; the owner decides on the host"
    );
    let key = caller["conversation_key"]
        .as_str()
        .filter(|key| !key.is_empty())
        .context("secrets_denied: inside a machine, only its agents ask for secrets")?;
    let payload = json!({"secret": method, "args": params, "caller": {"conversation_key": key}});
    ensure!(
        serde_json::to_vec(&payload)?.len() <= MAX_PAYLOAD,
        "secrets_too_large: a call from a machine is at most 1 MiB"
    );
    Ok(payload)
}

/// Inside a machine: hands an agent's call to the host and waits for its
/// answer. `announce` publishes the `host_call` event for the call's number.
pub fn forward(
    method: &str,
    params: Value,
    caller: &Value,
    announce: impl FnOnce(u64),
) -> Result<Value> {
    let wait = wait_of(method, &params);
    let payload = payload(method, params, caller)?;
    let _waiting = Waiting::take()
        .context("host_busy: too many secret calls wait for the host; try again shortly")?;
    let (call, answer) = host_calls::begin(payload)?;
    announce(call);
    host_calls::wait_for(call, &answer, wait)
}

/// Whether a call the host's link took is a secret call.
pub fn is_secret(payload: &Value) -> bool {
    payload.get("secret").is_some()
}

/// On the host: one of a machine's agents' secret calls, decided for its
/// machine-wrapped key. Everything but the agent's own key is the machine's
/// word and is not trusted: the core finds the agent's title and project in
/// the host's own listing.
pub fn serve(machine: &str, payload: &Value, stop: &AtomicBool) -> Result<Value> {
    let method = payload["secret"].as_str().unwrap_or_default();
    ensure!(
        AGENT_METHODS.contains(&method),
        "secrets_denied: a machine asks for secrets only as its agents"
    );
    let key = payload["caller"]["conversation_key"]
        .as_str()
        .context("secrets_denied: inside a machine, only its agents ask for secrets")?;
    let wrapped = vendetta_protocol::machine_key(machine, key)
        .context("secrets_denied: not one of the machine's agents")?;
    crate::people::secrets::seam::serve_agent(method, payload["args"].clone(), &wrapped, stop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent() -> Value {
        let key = vendetta_protocol::conversation_key("boot", "claude", 170, "100", "s-1");
        json!({"conversation_key": key, "owner": true, "cwd": "/w"})
    }

    #[test]
    fn a_machine_hands_its_agents_calls_and_nothing_of_the_owners() {
        let made = payload(SECRET_REVEAL, json!({"references": []}), &agent()).unwrap();
        assert_eq!(made["secret"], SECRET_REVEAL);
        assert_eq!(
            made["caller"],
            json!({"conversation_key": agent()["conversation_key"]})
        );
        assert!(
            made["caller"].get("owner").is_none(),
            "the machine's word on owner never crosses"
        );
        for owners in [
            "secret_decide",
            "secret_requests",
            "secret_policy_set",
            "secret_config",
        ] {
            let error = payload(owners, json!({}), &agent())
                .unwrap_err()
                .to_string();
            assert!(error.starts_with("secrets_denied"), "{owners}: {error}");
        }
        let nobody = json!({"conversation_key": null, "owner": true});
        assert!(
            payload(SECRET_STATUS, json!({}), &nobody).is_err(),
            "not an agent"
        );
        let big = json!({"fields": {"password": "x".repeat(MAX_PAYLOAD)}});
        let error = payload(SECRET_SAVE, big, &agent()).unwrap_err().to_string();
        assert!(error.starts_with("secrets_too_large"), "{error}");
    }

    #[test]
    fn the_machine_waits_as_long_as_the_owner_may_and_room() {
        assert_eq!(wait_of(SECRET_STATUS, &json!({})), SLACK);
        assert_eq!(
            wait_of(SECRET_REVEAL, &json!({})),
            Duration::from_millis(DEFAULT_WAIT_MS) + SLACK
        );
        assert_eq!(
            wait_of(SECRET_SAVE, &json!({"wait_ms": 10 * MAX_WAIT_MS})),
            Duration::from_millis(MAX_WAIT_MS) + SLACK
        );
    }

    #[test]
    fn the_host_wraps_the_agents_key_and_refuses_anything_else() {
        let stop = AtomicBool::new(false);
        let made = payload(SECRET_STATUS, json!({}), &agent()).unwrap();
        // The stand-in core answers unavailable; the call got that far.
        let error = serve("groceries", &made, &stop).unwrap_err().to_string();
        assert!(error.starts_with("secrets_unavailable"), "{error}");
        let mut owners = made.clone();
        owners["secret"] = json!("secret_decide");
        assert!(
            serve("groceries", &owners, &stop)
                .unwrap_err()
                .to_string()
                .starts_with("secrets_denied")
        );
        let mut wrapped = made.clone();
        wrapped["caller"]["conversation_key"] = json!(vendetta_protocol::machine_key(
            "other",
            made["caller"]["conversation_key"].as_str().unwrap()
        ));
        assert!(serve("groceries", &wrapped, &stop).is_err(), "no nesting");
        let mut host = made;
        host["caller"]["conversation_key"] = json!("pane:%1");
        assert!(
            serve("groceries", &host, &stop).is_err(),
            "only a machine's own agent's key"
        );
    }

    #[test]
    fn secret_calls_leave_room_for_plugin_commands() {
        let held: Vec<_> = (0..MAX_WAITING).map_while(|_| Waiting::take()).collect();
        assert_eq!(held.len(), MAX_WAITING);
        assert!(Waiting::take().is_none());
        drop(held);
        assert!(Waiting::take().is_some());
    }
}
