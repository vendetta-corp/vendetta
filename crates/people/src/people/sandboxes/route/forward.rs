//! Forwarding individual sandbox calls by handle, declared-agent guards,
//! routed read tracking, and prompt sender attribution.

use super::lifecycle::resume;
use super::{Handle, Target, WRAPPING, id_target, link, saved, timeout, wrap};
use crate::people::remote::text;
use crate::people::sandboxes::link::{Lease, Links};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_agents::agents::message_log::turns;
use vendetta_protocol::{sandbox_identity, sandbox_key};
use vendetta_protocol_rt::deadline;

/// The sandbox's own handle for `target` on this channel.
fn inner_id(lease: &mut Lease, target: &Target) -> Result<String> {
    crate::people::remote::inner_handle(
        |method, params| lease.call(method, params, Duration::from_secs(30)),
        &target.key,
        target.history,
    )
}

/// Forwards a call about one sandbox agent or entry, its handle replaced by
/// the sandbox's own, the answer's keys wrapped and handle the caller's.
pub(super) fn forward(links: &Links, target: &Target, method: &str, args: Value) -> Result<Value> {
    let mut args = args;
    ensure!(
        method != "restart_agent" || args["headless"] != true,
        "sandbox_unsupported: a sandbox's agents can't run without a terminal yet"
    );
    ensure!(
        method != "restart_agent" || args["login"].is_null(),
        "sandbox_unsupported: a sandbox decides its agents' logins itself"
    );
    WRAPPING.unwrap_prompts(&target.sandbox, method, &mut args);
    let mut result = forward_raw(links, target, method, args)?;
    WRAPPING.wrap_answer(&target.sandbox, method, &mut result);
    Ok(result)
}

/// [`forward`] without [`wrap`]: for what goes back to the sandbox as it came.
pub(super) fn forward_raw(
    links: &Links,
    target: &Target,
    method: &str,
    mut args: Value,
) -> Result<Value> {
    let link = link(links, &target.sandbox)?;
    let host_id = args["id"].clone();
    // Its handle there is part of the call's time.
    let within = timeout(method, &args);
    let mut result = deadline::by(Instant::now() + within, || {
        let mut lease = link.lease()?;
        args["id"] = json!(inner_id(&mut lease, target)?);
        lease.call(method, args, within)
    })?;
    crate::people::remote::restore_id(&mut result, host_id);
    Ok(result)
}

pub(super) fn by_id(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    method: &str,
    args: &Value,
) -> Result<Option<Value>> {
    // agent_info, agent_commands, rename_agent, and set_agent_choice may name a
    // conversation instead.
    if args.get("id").is_none()
        && let Some(key) = args["conversation_key"].as_str()
        && let Some((name, inner)) = sandbox_identity(key)
    {
        ensure!(
            method != "rename_agent" || !vendetta_agents::agents::bindings::is_declared(key, ""),
            "named_in_file: its project's vendetta.toml names it; rename it there"
        );
        let mut args = args.clone();
        args["conversation_key"] = json!(inner);
        let link = link(links, name)?;
        let mut result = link.call(method, args, Duration::from_secs(60))?;
        wrap(name, &mut result);
        if method == "agent_info" {
            crate::claude_proxy::state_limits(name, &mut result);
        }
        // The sandbox's own handle names nothing here.
        crate::people::remote::restore_id(&mut result, Value::Null);
        return Ok(Some(result));
    }
    let Some(target) = id_target(control, args)? else {
        return Ok(None);
    };
    if method == "send_message"
        && let Some(sent) = saved::take(control, links, args)?
    {
        return Ok(Some(sent));
    }
    // A history handle names a recorded conversation, which only these take.
    ensure!(
        !target.history || crate::people::remote::takes_history(method),
        "Unknown agent handle; call list_agents first"
    );
    if let Some(answer) = declared_guard(control, links, method, &target, args)? {
        return Ok(Some(answer));
    }
    if method == "resume_agent" {
        return resume(control, links, &target, args).map(Some);
    }
    if method == "send_message" {
        // Who sends it is the host's to say: a claim is checked as for the
        // host's own agents, and an agent's prompt is its own.
        let mut args = saved::callers(args);
        args["origin"] = control.origin_for_sandbox(args.get("origin").cloned())?;
        args["text"] = json!(attributed(
            links,
            &target,
            &args["origin"],
            text(&args, "text")
        )?);
        return forward(links, &target, method, args).map(Some);
    }
    if method == "send_image" {
        let mut args = args.clone();
        let origin = control.origin_for_sandbox(None)?;
        args["text"] = json!(attributed(links, &target, &origin, text(&args, "text"))?);
        return forward(links, &target, method, args).map(Some);
    }
    if matches!(method, "close_agent" | "close_idle_agent") {
        let close = |_: &mut dyn Handle| forward(links, &target, method, args.clone());
        return saved::closing(control, links, &target, close).map(Some);
    }
    let mut result = forward(links, &target, method, args.clone())?;
    if method == "agent_info" {
        crate::claude_proxy::state_limits(&target.sandbox, &mut result);
    }
    if method == "read_agent_messages" {
        mark_quiet(target_keys(links, &target).last(), &mut result);
    }
    if matches!(method, "read_agent_messages" | "read_agent_history") {
        note_read(control, &target, method, &result);
    }
    Ok(Some(result))
}

/// Says of each reply of a member of a group chat whether it is quiet: its host knows the groups,
/// and what the sandbox says of that is dropped.
pub(super) fn mark_quiet(conversation: Option<&String>, result: &mut Value) {
    let Some(messages) = result["messages"].as_array_mut() else {
        return;
    };
    let record = |message: &Value| serde_json::from_value(message["record"].clone()).ok();
    let records: Vec<_> = messages.iter().map(record).collect();
    let quiet = conversation.map_or_else(
        || vec![None; records.len()],
        |conversation| turns::are_replies_quiet(conversation, &records),
    );
    for (message, quiet) in messages.iter_mut().zip(quiet) {
        let Some(message) = message.as_object_mut() else {
            continue;
        };
        match quiet {
            Some(quiet) => message.insert("quiet".into(), json!(quiet)),
            None => message.remove("quiet"),
        };
    }
}

/// A sandbox member's replies its host manager read, noted as the host's own
/// reads are, so the relay does not tell it of them again (#261). Only while
/// some agent of that sandbox is muted: no other read can be a member's.
fn note_read(control: &mut dyn Handle, target: &Target, method: &str, result: &Value) {
    let anchors = read_anchors(method, result);
    let muted = vendetta_agents::agents::mutes::current()
        .iter()
        .any(|key| sandbox_identity(key).is_some_and(|(name, _)| name == target.sandbox));
    if anchors.is_empty() || !muted {
        return;
    }
    control.read_by_manager_routed(&mut |agents| read_member(target, agents), anchors);
}

/// The final replies' anchors a routed read returned: as the host computes
/// them for its own reads, over each reply's text, or as the history gives them.
pub(super) fn read_anchors(method: &str, result: &Value) -> Vec<String> {
    let messages = result["messages"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if method == "read_agent_messages" {
        messages
            .iter()
            .filter_map(|message| message["text"].as_str())
            .map(vendetta_protocol::reference::reply_anchor)
            .collect()
    } else {
        messages
            .iter()
            .filter_map(|message| message["anchor"].as_str().map(str::to_owned))
            .collect()
    }
}

/// The wrapped conversation key of the agent a routed read named: a history
/// entry's own, a live agent's as the host lists its process.
pub(super) fn read_member(target: &Target, agents: &[Value]) -> Option<String> {
    let key = sandbox_key(&target.sandbox, &target.key)?;
    if target.history {
        return Some(key);
    }
    agents
        .iter()
        .find(|agent| agent["process_key"].as_str() == Some(&key))
        .and_then(|agent| agent["conversation_key"].as_str())
        .map(str::to_owned)
}

/// The keys of the agent or conversation a handle names, wrapped: a live
/// agent's process key and, from the link's listing, its conversation's.
fn target_keys(links: &Links, target: &Target) -> Vec<String> {
    let mut keys: Vec<String> = sandbox_key(&target.sandbox, &target.key)
        .into_iter()
        .collect();
    if !target.history
        && let Some(link) = links.get(&target.sandbox)
        && let Some(entry) = link
            .agents_and_teams()
            .0
            .iter()
            .find(|entry| text(entry, "process_key") == target.key)
        && let Some(key) = sandbox_key(&target.sandbox, text(entry, "conversation_key"))
    {
        keys.push(key);
    }
    keys
}

/// A project file's agents in a sandbox are kept as the host's are: a stop
/// pauses one, a resume ends its pause, and idle closing and renaming never
/// touch one. `Some` answers the call here.
fn declared_guard(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    method: &str,
    target: &Target,
    args: &Value,
) -> Result<Option<Value>> {
    // The worker's own reconciler keeps them: its starts hold their own fence.
    if control.worker_caller()
        || !matches!(
            method,
            "close_agent" | "close_idle_agent" | "rename_agent" | "resume_agent"
        )
    {
        return Ok(None);
    }
    let keys = target_keys(links, target);
    let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    if !keys
        .iter()
        .any(|key| vendetta_agents::agents::bindings::is_declared(key, ""))
    {
        return Ok(None);
    }
    let id = text(args, "id").to_owned();
    match method {
        "close_idle_agent" => Ok(Some(serde_json::to_value(
            vendetta_protocol::rpc::agents::ClosedIdle {
                id,
                terminated: false,
                rejected: true,
            },
        )?)),
        "close_agent" => {
            let paused = vendetta_agents::agents::bindings::pause(&refs)?;
            let close = |_: &mut dyn Handle| forward(links, target, method, args.clone());
            let result = saved::closing(control, links, target, close);
            // Not stopped after all: not paused either. One still stopping
            // got the SIGTERM, and may be force stopped: it stays paused.
            if !result
                .as_ref()
                .is_ok_and(|result| result["terminated"] == true || result["stopping"] == true)
            {
                let _ = vendetta_agents::agents::bindings::unpause(&paused, &keys);
            }
            result.map(Some)
        }
        "rename_agent" => {
            bail!("named_in_file: its project's vendetta.toml names it; rename it there")
        }
        "resume_agent" => {
            ensure!(
                args["cwd"].is_null(),
                "declared: its project's vendetta.toml says which folder it runs in"
            );
            let claim = vendetta_agents::agents::bindings::claim_resume(&refs)?;
            let result = resume(control, links, target, args);
            if let Some(claim) = &claim {
                let failed = result
                    .as_ref()
                    .err()
                    .map(|error| format!("the resume may have started it ({error:#})"));
                let _ = vendetta_agents::agents::bindings::settle_resume(claim, failed);
            }
            result.map(Some)
        }
        _ => Ok(None),
    }
}

/// A prompt for a sandbox agent as the agent gets it: as `prompt_lines` writes
/// it, and in a shared conversation after the worker's line naming who sent it
/// (docs/protocol.md, "Who sent a prompt"), but for a slash command.
fn attributed(links: &Links, target: &Target, origin: &Value, prompt: &str) -> Result<String> {
    use vendetta_protocol::sharing::{Sender, with_sender};
    let from: vendetta_agents::agents::prompts::Origin = serde_json::from_value(origin.clone())?;
    let written = vendetta_protocol::prompt_lines::written(&from, prompt);
    if prompt.trim_start().starts_with('/') {
        return Ok(written);
    }
    let conversation = links.get(&target.sandbox).and_then(|link| {
        link.snapshot()
            .agents
            .iter()
            .find(|entry| text(entry, "process_key") == target.key)
            .and_then(|entry| sandbox_key(&target.sandbox, text(entry, "conversation_key")))
    });
    let process = sandbox_key(&target.sandbox, &target.key);
    let keys: Vec<&str> = conversation
        .iter()
        .chain(&process)
        .map(String::as_str)
        .collect();
    if crate::people::peers::shares::current()
        .given(&keys)
        .is_empty()
    {
        return Ok(written);
    }
    let me = crate::people::peers::peers()
        .map_or_else(crate::people::peers::identity::own_name, |peers| {
            peers.directory().me.display_name
        });
    let sender = match text(origin, "kind") {
        "person" => Sender {
            name: text(origin, "name").to_owned(),
            agent: (origin["via"]["kind"] == "agent").then(|| {
                origin["via"]["name"]
                    .as_str()
                    .unwrap_or("an agent")
                    .to_owned()
            }),
        },
        "agent" => Sender {
            name: me,
            agent: Some(origin["name"].as_str().unwrap_or("an agent").to_owned()),
        },
        _ => Sender {
            name: me,
            agent: None,
        },
    };
    Ok(with_sender(&sender, &from, prompt).unwrap_or(written))
}
