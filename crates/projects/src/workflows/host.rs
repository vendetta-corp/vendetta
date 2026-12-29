//! A sandbox's workflows are its host's (decision 10): inside one, its worker
//! asks the host over the link (`host_calls`) and keeps each answer briefly;
//! the host composes from its own config, the agent's project as it lists
//! it, and its roles from the sandbox's teams and its own. A link that does
//! not answer gives no text, never an error.

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_people::people::sandboxes::{host_calls, link::Link};
use vendetta_protocol::rpc::workflows::{Instructions, NamedRole, Role, Settings};

/// How long an answer serves before it is asked again, in the background.
const FRESH: Duration = Duration::from_secs(30);
/// How long a first ask waits on the host: a turn never waits long on a link
/// that is down.
const WAIT: Duration = Duration::from_secs(5);
/// How long no answer serves before the host is asked again, waited for.
const RETRY: Duration = Duration::from_secs(5);
/// The most answers kept.
const MAX_KEPT: usize = 256;

/// One ask's last answer: `Null` when the host did not answer.
struct Kept {
    value: Value,
    at: Instant,
    asking: bool,
}

vendetta_instance::instance_local! {
    static KEPT: Mutex<Option<HashMap<String, Kept>>> = Mutex::new(None);
}

fn with<R>(f: impl FnOnce(&mut HashMap<String, Kept>) -> R) -> R {
    let mut guard = KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    f(guard.get_or_insert_with(HashMap::new))
}

/// What to do with an ask: answer from what is kept, ask in the background
/// too, or ask now.
enum Plan {
    Kept(Value),
    Refresh(Value),
    Ask,
}

fn plan(slot: &str, now: Instant) -> Plan {
    with(|kept| match kept.get_mut(slot) {
        Some(held) if held.asking => Plan::Kept(held.value.clone()),
        Some(held) if held.value.is_null() && now.duration_since(held.at) >= RETRY => {
            held.asking = true;
            Plan::Ask
        }
        Some(held) if held.value.is_null() || now.duration_since(held.at) < FRESH => {
            Plan::Kept(held.value.clone())
        }
        Some(held) => {
            held.asking = true;
            Plan::Refresh(held.value.clone())
        }
        None => {
            if kept.len() >= MAX_KEPT {
                kept.clear();
            }
            kept.insert(
                slot.to_owned(),
                Kept {
                    value: Value::Null,
                    at: now,
                    asking: true,
                },
            );
            Plan::Ask
        }
    })
}

fn keep(slot: &str, value: Value) {
    with(|kept| {
        kept.insert(
            slot.to_owned(),
            Kept {
                value,
                at: Instant::now(),
                asking: false,
            },
        );
    });
}

fn ask_host(payload: Value) -> Value {
    host_calls::ask(payload, WAIT).unwrap_or_else(|error| {
        eprintln!("Workflows: the host did not answer: {error:#}");
        Value::Null
    })
}

/// The host's answer to `payload`, kept by `slot`: a stale one serves while
/// it is asked again; a first one is waited for, briefly.
fn asked(slot: &str, payload: Value) -> Value {
    match plan(slot, Instant::now()) {
        Plan::Kept(value) => value,
        Plan::Refresh(value) => {
            let asking = slot.to_owned();
            let spawned = vendetta_instance::Builder::new()
                .name("workflows-host".into())
                .spawn(move || keep(&asking, ask_host(payload)));
            if spawned.is_err() {
                with(|kept| {
                    if let Some(held) = kept.get_mut(slot) {
                        held.asking = false;
                    }
                });
            }
            value
        }
        Plan::Ask => {
            let value = ask_host(payload);
            keep(slot, value.clone());
            value
        }
    }
}

/// Inside a sandbox: the instructions for its agent `key` (its own key, as
/// this sandbox lists it), as the host composes them; none while the host
/// does not answer.
pub fn instructions(key: &str, role: Option<&str>) -> Instructions {
    let answer = asked(
        &format!("instructions:{key}:{}", role.unwrap_or_default()),
        json!({"workflows": "instructions", "args": {"key": key, "role": role}}),
    );
    let mut instructions: Instructions = serde_json::from_value(answer).unwrap_or_default();
    instructions.key = key.to_owned();
    instructions
}

/// Inside a sandbox: the named role `name` as the host's workflows for its
/// project declare it, with the workflow's name.
pub fn named_role(name: &str) -> Option<(String, NamedRole)> {
    let answer = asked(
        &format!("role:{name}"),
        json!({"workflows": "role", "args": {"name": name}}),
    );
    serde_json::from_value(answer).ok().flatten()
}

/// Inside a sandbox: the team settings of its project, as the host has them.
pub fn team_settings() -> Settings {
    serde_json::from_value(asked("team", json!({"workflows": "team"}))).unwrap_or_default()
}

/// Whether a call the host's link took is a sandbox's workflows ask.
pub(crate) fn is_ask(payload: &Value) -> bool {
    payload.get("workflows").is_some()
}

/// Roles of a sandbox agent: the Master as the host lists it, else manager
/// and member by the sandbox's teams (its listing's `manager`, `managers`)
/// and the host's, which keep sandbox agents by their wrapped keys.
fn roles(master: bool, entry: &Value, wrapped: &[String]) -> Vec<Role> {
    if master {
        return vec![Role::Master];
    }
    let teams = (!wrapped.is_empty()).then(vendetta_agents::agents::teams::current);
    let host = |check: &dyn Fn(&vendetta_agents::agents::teams::Teams, &str) -> bool| {
        teams
            .as_ref()
            .is_some_and(|teams| wrapped.iter().any(|key| check(teams, key)))
    };
    let mut roles = Vec::new();
    if entry["manager"] == true || host(&|teams, key| teams.is_manager(key)) {
        roles.push(Role::Manager);
    }
    if entry["managers"]
        .as_array()
        .is_some_and(|managers| !managers.is_empty())
        || host(&|teams, key| !teams.managers_of(key).is_empty())
    {
        roles.push(Role::Member);
    }
    if roles.is_empty() {
        roles.push(Role::Agent);
    }
    roles
}

/// On the host: a sandbox's ask, answered from this worker's workflows for
/// the agent it names, found in the sandbox's listing; nothing else the
/// sandbox says is taken.
pub fn serve(link: &Link, payload: &Value) -> Result<Value> {
    let sandbox = &link.sandbox;
    match payload["workflows"].as_str() {
        Some("team") => {
            let (project, _) =
                vendetta_people::people::sandboxes::route::listed_as(sandbox, &Value::Null);
            let mut settings = super::resolve::team_settings(&project);
            settings.headless = None;
            Ok(serde_json::to_value(settings)?)
        }
        Some("role") => {
            let (project, _) =
                vendetta_people::people::sandboxes::route::listed_as(sandbox, &Value::Null);
            let name = payload["args"]["name"].as_str().unwrap_or_default();
            let role = super::resolve::named_role(&project, name).map(|(workflow, mut role)| {
                role.team.headless = None;
                (workflow, role)
            });
            Ok(serde_json::to_value(role)?)
        }
        Some("instructions") => {
            let key = payload["args"]["key"].as_str().unwrap_or_default();
            ensure!(
                vendetta_protocol::sandbox_key(&sandbox.name, key).is_some(),
                "workflows: not a sandbox agent's key"
            );
            let (agents, _) = link.agents_and_teams();
            let entry = agents
                .iter()
                .find(|entry| {
                    entry["conversation_key"].as_str() == Some(key)
                        || entry["process_key"].as_str() == Some(key)
                })
                .context("workflows: not one of the sandbox's agents")?;
            let wrapped: Vec<String> = ["conversation_key", "process_key"]
                .iter()
                .filter_map(|field| entry[*field].as_str())
                .filter_map(|inner| vendetta_protocol::sandbox_key(&sandbox.name, inner))
                .collect();
            let (project, master) =
                vendetta_people::people::sandboxes::route::listed_as(sandbox, entry);
            let roles = roles(master, entry, &wrapped);
            // The role it took at its create, which the sandbox keeps.
            let named = payload["args"]["role"]
                .as_str()
                .filter(|_| !master)
                .filter(|name| super::resolve::named_role(&project, name).is_some())
                .map(str::to_owned);
            let roles = super::launch::with_base(&project, roles, named.as_deref());
            let effective = super::resolve::effective(&project, &roles, named.as_slice());
            Ok(serde_json::to_value(Instructions {
                key: key.to_owned(),
                project,
                roles,
                role: named,
                sections: effective.sections,
                text: effective.text,
                digest: effective.digest,
            })?)
        }
        _ => anyhow::bail!("workflows: no such ask"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_serves_while_fresh_then_is_asked_again_in_the_background() {
        let now = Instant::now();
        assert!(matches!(plan("t:a", now), Plan::Ask));
        // Asked once at a time: a second caller gets nothing yet.
        assert!(matches!(plan("t:a", now), Plan::Kept(Value::Null)));
        keep("t:a", json!({"text": "x"}));
        assert!(matches!(plan("t:a", Instant::now()), Plan::Kept(v) if v["text"] == "x"));
        let later = Instant::now() + FRESH + Duration::from_secs(1);
        assert!(matches!(plan("t:a", later), Plan::Refresh(v) if v["text"] == "x"));
        // While that refresh runs, the stale answer serves.
        assert!(matches!(plan("t:a", later), Plan::Kept(v) if v["text"] == "x"));
        // No answer serves briefly, then the host is asked again, waited for.
        keep("t:b", Value::Null);
        assert!(matches!(
            plan("t:b", Instant::now()),
            Plan::Kept(Value::Null)
        ));
        let retry = Instant::now() + RETRY + Duration::from_secs(1);
        assert!(matches!(plan("t:b", retry), Plan::Ask));
    }

    #[test]
    fn roles_come_from_the_sandboxes_teams_and_the_hosts() {
        assert_eq!(roles(true, &json!({"manager": true}), &[]), [Role::Master]);
        assert_eq!(
            roles(false, &json!({"manager": true, "managers": ["k"]}), &[]),
            [Role::Manager, Role::Member]
        );
        assert_eq!(roles(false, &json!({}), &[]), [Role::Agent]);
    }
}
