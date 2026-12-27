//! Forwarding individual sandbox calls by handle, declared-agent guards,
//! routed read tracking, and prompt sender attribution.

use super::lifecycle::resume;
use super::{Handle, Target, WRAPPING, id_target, link, timeout, wrap};
use crate::people::remote::text;
use crate::people::sandboxes::link::{Lease, Links};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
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
        // The sandbox's own handle names nothing here.
        crate::people::remote::restore_id(&mut result, Value::Null);
        return Ok(Some(result));
    }
    let Some(target) = id_target(control, args)? else {
        return Ok(None);
    };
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
        let mut args = args.clone();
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
    let result = forward(links, &target, method, args.clone())?;
    if matches!(method, "read_agent_messages" | "read_agent_history") {
        note_read(control, &target, method, &result);
    }
    Ok(Some(result))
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

/// A project file's agents in a sandbox are kept as the host's are: only
/// the owner stops, quits, or resumes one, idle closing and renaming never
/// do, and an owner's stop pauses it. `Some` answers the call here.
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
            "close_agent"
                | "close_idle_agent"
                | "send_image"
                | "send_message"
                | "rename_agent"
                | "resume_agent"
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
    use vendetta_agents::agents::bindings::OWNER_STOPS;
    let id = text(args, "id").to_owned();
    let owner = control.is_owner()?;
    match method {
        "close_idle_agent" => Ok(Some(serde_json::to_value(
            vendetta_protocol::rpc::agents::ClosedIdle {
                id,
                terminated: false,
                rejected: true,
            },
        )?)),
        "close_agent" if !owner => Ok(Some(serde_json::to_value(
            vendetta_protocol::rpc::agents::Closed {
                id,
                rejected: true,
                reason: Some(OWNER_STOPS.into()),
                ..Default::default()
            },
        )?)),
        "close_agent" => {
            let paused = vendetta_agents::agents::bindings::pause(&refs)?;
            let result = forward(links, target, method, args.clone());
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
        "send_image" | "send_message"
            if !owner && vendetta_agents::agents::prompts::quits(text(args, "text")) =>
        {
            use vendetta_protocol::rpc::conversation::{SendRefusal, Sent};
            Ok(Some(serde_json::to_value(Sent {
                reason: Some(SendRefusal::Other(OWNER_STOPS.into())),
                ..Sent::refused(&id)
            })?))
        }
        "rename_agent" => {
            bail!("named_in_file: its project's vendetta.toml names it; rename it there")
        }
        "resume_agent" => {
            control
                .require_owner(method)
                .context(vendetta_agents::agents::bindings::OWNER_RESUMES)?;
            let claim = vendetta_agents::agents::bindings::claim_owner_resume(&refs)?;
            let result = resume(control, links, target, args);
            if let Some(claim) = &claim {
                let failed = result
                    .as_ref()
                    .err()
                    .map(|error| format!("the owner's resume may have started it ({error:#})"));
                let _ = vendetta_agents::agents::bindings::settle_owner_resume(claim, failed);
            }
            result.map(Some)
        }
        _ => Ok(None),
    }
}

/// The refusal of a `deliver_first` that quits a declared agent, from anyone but
/// the owner. Another agent's quit goes by its key alone: a pane may hold another.
pub(super) fn first_quit(control: &mut dyn Handle, args: &mut Value) -> Result<Option<Value>> {
    use vendetta_agents::agents::{bindings, prompts};
    use vendetta_protocol::rpc::launch::{Delivered, FirstOutcome};
    if !prompts::quits(text(args, "prompt")) || control.worker_caller() || control.is_owner()? {
        return Ok(None);
    }
    if bindings::is_declared(text(args, "agent"), "") {
        return Ok(Some(serde_json::to_value(Delivered {
            outcome: FirstOutcome::Refused,
            reason: Some(bindings::OWNER_STOPS.into()),
            conversation_key: None,
            row: None,
        })?));
    }
    if let Some(args) = args.as_object_mut() {
        args.remove("pane");
        args.remove("server_key");
    }
    Ok(None)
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
