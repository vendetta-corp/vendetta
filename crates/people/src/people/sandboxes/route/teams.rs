//! Team, mute, update-setting, and member deletion calls routed by agent key.

use super::listings::sandbox_history;
use super::{Handle, host_key, link, timeout, unwrap_key, wrap};
use crate::people::{
    remote::Sides,
    sandboxes::{chats, link::Links},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};
use vendetta_protocol::{sandbox_identity, sandbox_key};

/// Calls naming agents by key, in `fields`: all of one sandbox, or none.
/// A host manager's team, which may hold sandbox agents, stays on the host:
/// calls about it are the host's. Otherwise agents of the host are refused
/// the calls that change a sandbox's teams or mutes.
pub(super) fn keys_call(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    method: &str,
    args: &Value,
    fields: &[&str],
) -> Result<Option<Value>> {
    if host_team_call(method, args) {
        return Ok(None);
    }
    if method == "delete_agent" {
        return delete_member(control, links, args, fields);
    }
    forward_keys(control, links, method, args, fields, false)
}

/// [`keys_call`]'s forwarding: `led`, a host manager deleting its own member,
/// may change what an agent otherwise may not.
fn forward_keys(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    method: &str,
    args: &Value,
    fields: &[&str],
    led: bool,
) -> Result<Option<Value>> {
    let keys = crate::people::remote::keys_in(args, fields);
    let sandboxes: std::collections::BTreeSet<&str> = keys
        .iter()
        .filter_map(|key| sandbox_identity(key).map(|(name, _)| name))
        .collect();
    if sandboxes.is_empty() {
        return Ok(None);
    }
    ensure!(
        sandboxes.len() == 1 && keys.iter().all(|key| sandbox_identity(key).is_some()),
        "sandbox_unsupported: a call naming agents of the host and a sandbox, or of two sandboxes; teams stay on one side"
    );
    if matches!(
        method,
        "mute_agents"
            | "assign_agents"
            | "release_agents"
            | "delete_agent"
            | "set_managers"
            | "set_team_updates"
    ) && !led
    {
        if control.agent_caller()? {
            bail!(
                "sandbox_unsupported: an agent manages only its own team, never a sandbox's agents"
            );
        }
        control.require_owner_or_worker(method)?;
    }
    if method == "quiet_schedule" {
        if control.agent_caller()? {
            bail!("sandbox_unsupported: an agent never marks a sandbox's quiet turns");
        }
        control.require_scheduler_or_owner(method)?;
    }
    let name = *sandboxes.iter().next().unwrap();
    let mut args = args.clone();
    for field in fields {
        match args.get_mut(*field) {
            Some(Value::String(key)) => *key = unwrap_key(name, key)?.to_owned(),
            Some(Value::Array(items)) => {
                for item in items {
                    if let Value::String(key) = item {
                        *key = unwrap_key(name, key)?.to_owned();
                    }
                }
            }
            _ => {}
        }
    }
    let link = link(links, name)?;
    let mut result = link.call(method, args.clone(), timeout(method, &args))?;
    wrap(name, &mut result);
    Ok(Some(result))
}

/// A change of a `list` of agents that may be of the host and of sandboxes, on
/// each side that runs some: one answer, or what each side did.
pub(super) fn list_call(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    method: &str,
    args: &Value,
    list: &str,
) -> Result<Option<Value>> {
    let mut on: BTreeMap<Option<&str>, Vec<&str>> = BTreeMap::new();
    for key in crate::people::remote::keys_in(args, &[list]) {
        let sandbox = sandbox_identity(key).map(|(name, _)| name);
        on.entry(sandbox).or_default().push(key);
    }
    if on.len() < 2 {
        return keys_call(control, links, method, args, &[list]);
    }
    let mut sides = Sides::default();
    for (sandbox, keys) in on {
        let mut part = args.clone();
        part[list] = json!(keys);
        let answer = match sandbox {
            None => control.call_local(method, part),
            Some(_) => keys_call(control, links, method, &part, &[list])
                .and_then(|answer| answer.context("The sandbox answered nothing")),
        };
        sides.add(sandbox.unwrap_or("this host"), list, answer);
    }
    sides.answer()
}

/// Whether a team call is about a host manager's team, which the host keeps
/// though it holds sandbox agents: assigning to a host manager, releasing
/// from one or from every team when the host leads them, setting host
/// managers, and muting host-led members.
fn host_team_call(method: &str, args: &Value) -> bool {
    host_team_call_in(&vendetta_agents::agents::teams::current(), method, args)
}

pub(super) fn host_team_call_in(
    teams: &vendetta_agents::agents::teams::Teams,
    method: &str,
    args: &Value,
) -> bool {
    let led = |key: &str| sandbox_identity(key).is_some() && !teams.managers_of(key).is_empty();
    let keys = |field: &str| -> Vec<&str> {
        match &args[field] {
            Value::String(key) => vec![key.as_str()],
            Value::Array(items) => items.iter().filter_map(Value::as_str).collect(),
            _ => Vec::new(),
        }
    };
    match method {
        "assign_agents" => args["manager"].as_str().is_some_and(host_key),
        "release_agents" => match args["manager"].as_str() {
            Some(manager) => host_key(manager),
            None => keys("agents").into_iter().any(led),
        },
        "set_managers" => {
            let managers = keys("managers");
            managers.iter().any(|manager| host_key(manager))
                || managers.is_empty() && keys("agent").into_iter().any(led)
        }
        "mute_agents" => {
            let agents = keys("agents");
            !agents.is_empty() && agents.into_iter().all(led)
        }
        _ => false,
    }
}

/// `set_team_updates`: naming a sandbox manager it is forwarded, and its
/// sandbox stores that manager's own setting whatever its global one is;
/// naming none, the host commits its own, then each of its sandboxes is
/// marked to follow, within its own refresh.
pub(super) fn set_team_updates(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    args: &Value,
) -> Result<Option<Value>> {
    if let Some(agent) = args["agent"].as_str() {
        let Some((name, _)) = sandbox_identity(agent) else {
            return Ok(None);
        };
        if control.agent_caller()? {
            bail!("owner_only: only the owner sets Manager updates; an agent may not");
        }
        control.require_owner_or_worker("set_team_updates")?;
        let mut result = keys_call(control, links, "set_team_updates", args, &["agent"])?;
        // The answer names the manager as its sandbox's key.
        if let Some(result) = result.as_mut() {
            result["agent"] = result["agent"]
                .as_str()
                .and_then(|inner| vendetta_protocol::sandbox_key(name, inner))
                .map_or(Value::Null, Value::String);
        }
        return Ok(result);
    }
    let result = control.call("set_team_updates", args.clone())?;
    for link in links.all() {
        link.mark_teams();
    }
    Ok(Some(result))
}

/// `delete_agent` of a sandbox agent: a host manager may delete its own
/// member, unless another manager leads it too, as on the host; once
/// deleted, its topics and chats here go as the host's own agent's do, and it
/// leaves the host's teams and mutes.
fn delete_member(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    args: &Value,
    fields: &[&str],
) -> Result<Option<Value>> {
    let key = args["agent"].as_str().unwrap_or_default().to_owned();
    // Of a removed sandbox only what is kept here is left: the host deletes that.
    if chats::is_removed(links, &key)? {
        return Ok(None);
    }
    let managers: Vec<String> = vendetta_agents::agents::teams::current()
        .managers_of(&key)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let led = if control.agent_caller()? && !managers.is_empty() {
        let caller = control.team_creator()?;
        ensure!(
            caller.is_some_and(|caller| managers == [caller]),
            "An agent deletes only members of its own team that no other manager leads"
        );
        true
    } else {
        false
    };
    let entry = exited_entry(links, &key);
    let mut args = args.clone();
    super::lifecycle::unless_kept(control, &mut args);
    if led {
        args["for_manager"] = json!(true);
    }
    // Declared by this host's own list too, as the sandbox was last told it.
    if args["for_manager"] == true && vendetta_agents::agents::bindings::is_declared(&key, "") {
        use vendetta_protocol::rpc::teams::{AgentDeleted, DECLARED};
        return Ok(Some(serde_json::to_value(AgentDeleted {
            agent: key,
            rejected: true,
            reason: Some(DECLARED.into()),
            ..AgentDeleted::default()
        })?));
    }
    let result = match forward_keys(control, links, "delete_agent", &args, fields, led) {
        // One its sandbox no longer knows, such as a Master that ended before
        // its first turn, whose chats remain here: the host deletes those.
        Err(error) if !led && is_unknown_agent(&error) => return Ok(None),
        result => result.map_err(stays)?,
    };
    if let Some(deleted) = &result
        && deleted["deleted"] == true
    {
        // Its log here, by the name the caller gave it: the sandbox's answer names nothing.
        let conversation = match (sandbox_identity(&key), &entry) {
            (Some((_, inner)), _) if vendetta_protocol::conversation_identity(inner).is_some() => {
                Some(key.clone())
            }
            (_, entry) => (entry.as_ref()).map(vendetta_agents::agents::lifecycle::conversation),
        };
        // A failure is told where it happens.
        let _ = vendetta_agents::agents::message_log::forget(conversation.as_slice());
        // The sandbox deleted it: what the host cannot settle never says otherwise.
        let settle = || {
            // One quiet for longer than its listings go back is known here by its chats.
            let entries = match entry {
                Some(entry) => vec![entry],
                None => vendetta_agents::agents::lifecycle::orphaned(&key)?,
            };
            if entries.is_empty() {
                return Ok(());
            }
            let server = control.server_key()?;
            let plan =
                vendetta_agents::agents::deletion::planned(&server, Vec::new(), &[], entries)?;
            control.carry_out_deletion(&plan)
        };
        if let Err(error) = settle() {
            eprintln!("Deleting the chats of {key}: {error:#}");
        }
        let gone = |stored: &str| stored == key;
        let _ = vendetta_agents::agents::teams::update(|teams| Ok(teams.forget(gone)));
        let _ = vendetta_agents::agents::mutes::update(|mutes| {
            vendetta_agents::agents::kept::forget(mutes, gone);
            Ok(())
        });
        vendetta_agents::agents::relay::acted(None, std::slice::from_ref(&key));
    }
    Ok(result)
}

/// The entry the host's deletion of sandbox agent `key` takes, read before the
/// sandbox forgets it: its conversation and last process, as it lists them.
fn exited_entry(links: &Arc<Links>, key: &str) -> Option<vendetta_agents::agents::history::Entry> {
    let (name, inner) = sandbox_identity(key)?;
    let link = link(links, name).ok()?;
    let named = match vendetta_protocol::conversation_identity(inner) {
        Some(_) => "conversation_key",
        None => "process_key",
    };
    let find = || {
        let (_, history) = sandbox_history(&link, usize::MAX);
        let agents = link.snapshot().agents;
        let known = agents
            .iter()
            .chain(&history)
            .find(|one| one[named] == inner)?;
        vendetta_agents::agents::lifecycle::exited_entry(
            &sandbox_key(name, known["conversation_key"].as_str()?)?,
            &sandbox_key(name, known["process_key"].as_str()?)?,
        )
    };
    find().or_else(|| {
        link.refresh_now(links);
        find()
    })
}

/// Why a chat of a stopped sandbox, or of an older one, is not deleted.
pub(super) fn stays(error: anyhow::Error) -> anyhow::Error {
    let said = error.to_string();
    // It would delete one started again since: it is asked once it is updated.
    if said.contains("unknown field `unused_since_ms`") {
        return anyhow::anyhow!("sandbox_updating: its sandbox needs the update");
    }
    let Some((name, why)) = said
        .strip_prefix("sandbox_stopped: ")
        .and_then(|said| said.split_once(' '))
    else {
        return error;
    };
    let (is, first) = match why {
        "is stopped" => ("is stopped", "start it"),
        _ => ("has no container", "create it again"),
    };
    anyhow::anyhow!(
        "sandbox_stopped: {name} {is}, so its chat stays; {first}, then delete the chat"
    )
}

pub(super) fn is_unknown_agent(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.to_string().starts_with("unknown_agent:"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::rpc::teams::DeleteAgent;

    /// An older sandbox knows no `unused_since_ms`, and would delete a chat started again.
    #[test]
    fn a_waiting_deletion_waits_for_a_sandbox_to_be_updated() {
        #[derive(Debug, serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Older {
            #[serde(rename = "agent")]
            _agent: String,
        }
        let asked = DeleteAgent {
            agent: "a".into(),
            unused_since_ms: Some(1),
            ..Default::default()
        };
        let asked = serde_json::to_value(asked).unwrap();
        let refused = serde_json::from_value::<Older>(asked).unwrap_err();
        let said = stays(anyhow::anyhow!("delete_agent: {refused}")).to_string();
        assert!(vendetta_protocol::sandbox_not_ready(&said), "{said}");
    }
}
