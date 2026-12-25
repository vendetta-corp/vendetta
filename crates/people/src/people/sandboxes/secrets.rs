//! Secrets for a sandbox's agents (docs/protocol.md, "Sandboxes and people"):
//! inside a sandbox, its worker hands every `secret_*` call to its host as a
//! `host_call`; the host decides for the agent's sandbox-wrapped key, its
//! project the sandbox project, and answers values over the link into the
//! command that asked. The sandbox holds no vault and decides nothing; the
//! host trusts nothing it says but which of its own agents asks.

use super::host_calls;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::Duration,
};
use vendetta_protocol::Event;
use vendetta_protocol::rpc::plugins::HOST_COMMAND_TIME;
use vendetta_protocol::secrets::{
    AgentRef, DEFAULT_WAIT_MS, MAX_WAIT_MS, SECRET_ASK, SECRET_CALLER, SECRET_GRANTS,
    SECRET_REQUEST, SECRET_REVEAL, SECRET_REVOKE, SECRET_SAVE, SECRET_SAVE_CHECK, SECRET_SEARCH,
    SECRET_STATUS,
};
use vendetta_secrets::Handing;

/// What a sandbox's agents call; the owner's methods, `secret_config`, and
/// `secret_confirm` (a sandbox's config is not the owner's)
/// never cross: nothing in a sandbox is the owner. `secret_caller` is
/// signed by the host, for the agent's sandbox-wrapped key, so a filler on the
/// host (brave-mcp, through the tools gateway) can name it.
const AGENT_METHODS: [&str; 10] = [
    SECRET_CALLER,
    SECRET_STATUS,
    SECRET_SEARCH,
    SECRET_REQUEST,
    SECRET_REVEAL,
    SECRET_SAVE,
    SECRET_SAVE_CHECK,
    SECRET_ASK,
    SECRET_GRANTS,
    SECRET_REVOKE,
];
/// A call's JSON at most: a save's eight 16 KiB values, escaped, with room.
const MAX_PAYLOAD: usize = 1024 * 1024;
/// Secret calls waiting on the host at once, so plugin commands still fit
/// among the host's calls.
const MAX_WAITING: usize = 16;
/// Room beyond the owner's wait for the host's own work and the link.
const SLACK: Duration = Duration::from_secs(40);

vendetta_instance::instance_local! {
    static WAITING: AtomicUsize = AtomicUsize::new(0);
}

/// Whether this worker hands `method` to its host: every secret method,
/// inside a sandbox.
pub fn forwards(method: &str) -> bool {
    method.starts_with("secret_") && vendetta_base::settings::sandboxes::inside()
}

/// How long the sandbox waits for its host's answer: the owner's wait the
/// call names (90 s by default, at most 10 minutes), and room.
fn wait_of(method: &str, params: &Value) -> Duration {
    let owner = match method {
        SECRET_REQUEST | SECRET_REVEAL | SECRET_SAVE | SECRET_SAVE_CHECK | SECRET_ASK => {
            params["wait_ms"]
                .as_u64()
                .unwrap_or(DEFAULT_WAIT_MS)
                .min(MAX_WAIT_MS)
        }
        _ => 0,
    };
    Duration::from_millis(owner) + SLACK
}

/// How long the sandbox waits for the answer to a call its host took.
pub(crate) fn patience(payload: &Value) -> Duration {
    match payload["secret"].as_str() {
        Some(method) => wait_of(method, &payload["args"]),
        None => HOST_COMMAND_TIME,
    }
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

/// What the sandbox hands its host: the method, its arguments, and the agent
/// that asks, as this sandbox's worker found it.
fn payload(method: &str, params: Value, caller: &Value) -> Result<Value> {
    ensure!(
        AGENT_METHODS.contains(&method),
        "secrets_denied: inside a sandbox only its agents ask for secrets; the owner decides on the host"
    );
    let key = caller["conversation_key"]
        .as_str()
        .filter(|key| !key.is_empty())
        .context("secrets_denied: inside a sandbox, only its agents ask for secrets")?;
    let payload = json!({"secret": method, "args": params, "caller": {"conversation_key": key}});
    ensure!(
        serde_json::to_vec(&payload)?.len() <= MAX_PAYLOAD,
        "secrets_too_large: a call from a sandbox is at most 1 MiB"
    );
    Ok(payload)
}

/// Inside a sandbox: hands an agent's call to the host and waits for its
/// answer, or until `gone`: its caller hung up, which ends the call there too.
/// `announce` publishes the `host_call` and `host_call_ended` events.
pub fn forward(
    method: &str,
    params: Value,
    caller: &Value,
    gone: &AtomicBool,
    announce: impl Fn(&Event),
) -> Result<Value> {
    let wait = wait_of(method, &params);
    let payload = payload(method, params, caller)?;
    let _waiting = Waiting::take()
        .context("host_busy: too many secret calls wait for the host; try again shortly")?;
    let (call, answer) = host_calls::begin(payload)?;
    announce(&Event::HostCall { call });
    host_calls::wait_while(call, &answer, wait, gone, || {
        announce(&Event::HostCallEnded { call });
    })
}

/// Whether a call the host's link took is a secret call.
pub(crate) fn is_secret(payload: &Value) -> bool {
    payload.get("secret").is_some()
}

/// Whether it hands over values to save.
pub(crate) fn is_save(payload: &Value) -> bool {
    payload["secret"] == SECRET_SAVE
}

/// On the host: one of a sandbox's agents' secret calls, decided for its
/// sandbox-wrapped key. Everything but the agent's own key is the sandbox's
/// word and is not trusted: the core finds the agent's title and project in
/// the host's own listing.
pub fn serve(sandbox: &str, payload: &Value, stop: &AtomicBool) -> Result<Handing<'static>> {
    let method = payload["secret"].as_str().unwrap_or_default();
    ensure!(
        AGENT_METHODS.contains(&method),
        "secrets_denied: a sandbox asks for secrets only as its agents"
    );
    let key = payload["caller"]["conversation_key"]
        .as_str()
        .context("secrets_denied: inside a sandbox, only its agents ask for secrets")?;
    let wrapped = vendetta_protocol::sandbox_key(sandbox, key)
        .context("secrets_denied: not one of the sandbox's agents")?;
    if method == SECRET_CALLER {
        ensure!(
            running_agent(sandbox, key).is_some(),
            "secrets_denied: not one of the sandbox's running agents"
        );
        return Ok(Handing::plain(vendetta_secrets::methods::serve_caller(
            crate::secrets::worker(),
            &payload["args"],
            &wrapped,
        )));
    }
    let agent = agent_ref(sandbox, key, wrapped, &listed(sandbox));
    Ok(crate::people::secrets::seam::serve_agent(
        method,
        payload["args"].clone(),
        agent,
        stop,
    ))
}

/// The agents a sandbox's link lists now.
fn listed(sandbox: &str) -> Vec<Value> {
    super::link::links()
        .and_then(|links| links.get(sandbox))
        .map(|link| link.agents_and_teams().0)
        .unwrap_or_default()
}

/// The sandbox's running agent `key` names: from the host's copy of its
/// listing, else asked of its worker once, which looks afresh for one that
/// just started (#684). A key no agent has is refused at once.
fn running_agent(sandbox: &str, key: &str) -> Option<Value> {
    if let Some(entry) = listed_agent(&listed(sandbox), key) {
        return Some(entry.clone());
    }
    super::link::links()?.get(sandbox)?.known_agent(key)
}

fn listed_agent<'a>(listed: &'a [Value], key: &str) -> Option<&'a Value> {
    listed.iter().find(|entry| {
        entry["conversation_key"].as_str() == Some(key)
            || entry["process_key"].as_str() == Some(key)
    })
}

/// On the host: the sandbox agent a caller token's sandbox-wrapped `key`
/// names, while it runs there ([`running_agent`]), with that sandbox.
pub fn caller(key: &str) -> Option<(String, AgentRef)> {
    let (sandbox, inner) = vendetta_protocol::sandbox_identity(key)?;
    let entry = running_agent(sandbox, inner)?;
    Some((
        sandbox.to_owned(),
        agent_ref(sandbox, inner, key.to_owned(), std::slice::from_ref(&entry)),
    ))
}

/// The agent as the host knows it: its title and provider from the
/// sandbox's listing, shown only; its project is the sandbox project.
fn agent_ref(sandbox: &str, key: &str, wrapped: String, listed: &[Value]) -> AgentRef {
    let entry = listed_agent(listed, key);
    let text = |name: &str, max: usize| {
        entry
            .and_then(|entry| entry[name].as_str())
            .map(|text| crate::people::secrets::clean(text, max))
            .filter(|text| !text.is_empty())
    };
    AgentRef {
        conversation_key: wrapped,
        title: text("title", 120),
        provider: text("provider", 20),
        project: Some(sandbox.to_owned()),
        sandbox: Some(sandbox.to_owned()),
        person: None,
        worker: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent() -> Value {
        let key = vendetta_protocol::conversation_key("boot", "claude", 170, "100", "s-1");
        json!({"conversation_key": key, "owner": true, "cwd": "/w"})
    }

    #[test]
    fn a_sandbox_hands_its_agents_calls_and_nothing_of_the_owners() {
        let made = payload(SECRET_REVEAL, json!({"references": []}), &agent()).unwrap();
        assert_eq!(made["secret"], SECRET_REVEAL);
        assert_eq!(
            made["caller"],
            json!({"conversation_key": agent()["conversation_key"]})
        );
        assert!(
            made["caller"].get("owner").is_none(),
            "the sandbox's word on owner never crosses"
        );
        for owners in [
            "secret_decide",
            "secret_requests",
            "secret_policy_set",
            "secret_config",
            "secret_confirm",
            "secret_run",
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
    fn a_sandbox_agents_caller_token_is_the_hosts_for_a_listed_agent_alone() {
        let made = payload(SECRET_CALLER, json!({}), &agent()).unwrap();
        assert_eq!(made["secret"], SECRET_CALLER);
        // No link lists the agent: the host signs nothing.
        let error = serve("groceries", &made, &AtomicBool::new(false))
            .err()
            .unwrap()
            .to_string();
        assert!(error.starts_with("secrets_denied"), "{error}");
        let key = agent()["conversation_key"].as_str().unwrap().to_owned();
        let wrapped = vendetta_protocol::sandbox_key("groceries", &key).unwrap();
        assert!(caller(&wrapped).is_none(), "no link lists it");
        assert!(caller(&key).is_none(), "not a sandbox's key");
    }

    #[test]
    fn the_sandbox_waits_as_long_as_the_owner_may_and_room() {
        assert_eq!(wait_of(SECRET_STATUS, &json!({})), SLACK);
        assert_eq!(
            wait_of(SECRET_REVEAL, &json!({})),
            Duration::from_millis(DEFAULT_WAIT_MS) + SLACK
        );
        assert_eq!(
            wait_of(SECRET_SAVE, &json!({"wait_ms": 10 * MAX_WAIT_MS})),
            Duration::from_millis(MAX_WAIT_MS) + SLACK
        );
        // The check a save starts with asks the owner too, for the agent as the save does.
        assert_eq!(
            wait_of(SECRET_SAVE_CHECK, &json!({"wait_ms": 1000})),
            Duration::from_secs(1) + SLACK
        );
        assert!(payload(SECRET_SAVE_CHECK, json!({}), &agent()).is_ok());
    }

    #[test]
    fn the_host_wraps_the_agents_key_and_refuses_anything_else() {
        let stop = AtomicBool::new(false);
        let made = payload(SECRET_STATUS, json!({}), &agent()).unwrap();
        let mut owners = made.clone();
        owners["secret"] = json!("secret_decide");
        assert!(
            serve("groceries", &owners, &stop)
                .err()
                .unwrap()
                .to_string()
                .starts_with("secrets_denied")
        );
        let mut wrapped = made.clone();
        wrapped["caller"]["conversation_key"] = json!(vendetta_protocol::sandbox_key(
            "other",
            made["caller"]["conversation_key"].as_str().unwrap()
        ));
        assert!(serve("groceries", &wrapped, &stop).is_err(), "no nesting");
        let mut host = made;
        host["caller"]["conversation_key"] = json!("pane:%1");
        assert!(
            serve("groceries", &host, &stop).is_err(),
            "only a sandbox's own agent's key"
        );
    }

    #[test]
    fn the_host_names_the_agent_from_its_own_listing_and_project() {
        let key = agent()["conversation_key"].as_str().unwrap().to_owned();
        let wrapped = vendetta_protocol::sandbox_key("groceries", &key).unwrap();
        let listed = [
            json!({"conversation_key": key, "title": "Fix\ncart", "provider": "claude",
            "project": "elsewhere"}),
        ];
        let made = agent_ref("groceries", &key, wrapped.clone(), &listed);
        assert_eq!(made.conversation_key, wrapped);
        assert_eq!(made.title.as_deref(), Some("Fixcart"));
        assert_eq!(made.provider.as_deref(), Some("claude"));
        assert_eq!(
            made.project.as_deref(),
            Some("groceries"),
            "never the sandbox's word"
        );
        assert_eq!(made.sandbox.as_deref(), Some("groceries"));
        let unlisted = agent_ref("groceries", &key, wrapped, &[]);
        assert!(unlisted.title.is_none());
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
