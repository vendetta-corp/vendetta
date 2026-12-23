//! Forwarding individual sandbox calls by handle, declared-agent guards,
//! routed read tracking, and prompt sender attribution.

use super::lifecycle::resume;
use super::{Handle, Target, id_target, link, timeout, wrap};
use crate::people::remote::{PassedOn, text};
use crate::people::sandboxes::link::Links;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use vendetta_protocol::{sandbox_identity, sandbox_key};

/// Forwards a call about one sandbox agent or entry, its handle replaced by
/// the sandbox's own, the answer's keys wrapped and handle the caller's.
pub(super) fn forward(
    control: &mut dyn Handle,
    links: &Links,
    target: &Target,
    method: &str,
    mut args: Value,
) -> Result<Value> {
    let key = sandbox_key(&target.sandbox, &target.key).context("Not a sandbox's key")?;
    control.pass_on(method, PassedOn::to(key, target.history), &mut args)?;
    let mut result = forward_raw(links, target, method, args)?;
    wrap(&target.sandbox, &mut result);
    Ok(result)
}

/// [`forward`] without [`wrap`]: for what goes back to the sandbox as it came.
pub(super) fn forward_raw(
    links: &Links,
    target: &Target,
    method: &str,
    args: Value,
) -> Result<Value> {
    let link = link(links, &target.sandbox)?;
    let mut lease = link.lease()?;
    let host_id = args["id"].clone();
    let timeout = timeout(method, &args);
    let mut result = crate::people::remote::call_inner(
        |method, params, timeout| lease.call(method, params, timeout),
        &target.key,
        target.history,
        method,
        args,
        timeout,
    )?;
    crate::people::remote::restore_id(&mut result, host_id);
    Ok(result)
}

pub(super) fn by_id(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    method: &str,
    args: &Value,
) -> Result<Option<Value>> {
    // agent_info, agent_commands, and rename_agent may name a conversation instead.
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
        return Ok(Some(result));
    }
    let Some(target) = id_target(control, args)? else {
        return Ok(None);
    };
    // A history handle names a recorded conversation, which only these take.
    ensure!(
        !target.history
            || matches!(
                method,
                "resume_agent"
                    | "agent_info"
                    | "agent_commands"
                    | "rename_agent"
                    | "read_agent_history"
                    // What a chat still reads of an agent that has exited.
                    | "read_agent_messages"
                    | "read_agent_page"
                    | "read_agent_file_image"
            ),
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
        ));
        return forward(control, links, &target, method, args).map(Some);
    }
    if method == "send_image" {
        let mut args = args.clone();
        let origin = control.origin_for_sandbox(None)?;
        args["text"] = json!(attributed(links, &target, &origin, text(&args, "text")));
        return forward(control, links, &target, method, args).map(Some);
    }
    let result = forward(control, links, &target, method, args.clone())?;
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

/// Whether the sandbox, asked now, lists the live agent with no stop under way.
fn runs_on(links: &Links, target: &Target) -> bool {
    let listed = link(links, &target.sandbox)
        .and_then(|link| link.call("list_agents", json!({}), timeout("list_agents", &json!({}))));
    listed.is_ok_and(|listed| {
        listed["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|agent| text(agent, "process_key") == target.key && agent["stopping_ms"].is_null())
    })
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
            "close_agent" | "close_idle_agent" | "send_message" | "rename_agent" | "resume_agent"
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
    const KEPT: &str =
        "declared: its project's vendetta.toml keeps it running; only the owner stops it";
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
                reason: Some(KEPT.into()),
                ..Default::default()
            },
        )?)),
        "close_agent" => {
            let paused = vendetta_agents::agents::bindings::pause(&refs)?;
            let result = forward(control, links, target, method, args.clone());
            // Not stopped after all: not paused either. One still stopping
            // got the SIGTERM, and may be force stopped, and one whose stop was
            // cut off may have ended: both stay paused.
            let refused = match &result {
                Ok(result) => result["terminated"] != true && result["stopping"] != true,
                Err(error) => !vendetta_protocol_rt::uncertain(error),
            };
            if refused {
                let _ = vendetta_agents::agents::bindings::unpause(&paused, &keys);
                // Paused before: by a stop that was cut off, unless it is
                // stopping or gone.
                if paused.is_empty() && runs_on(links, target) {
                    let _ = vendetta_agents::agents::bindings::runs_on(&keys);
                }
            }
            result.map(Some)
        }
        "send_message" if !owner && vendetta_agents::agents::prompts::quits(text(args, "text")) => {
            use vendetta_protocol::rpc::conversation::{SendRefusal, Sent};
            Ok(Some(serde_json::to_value(Sent {
                reason: Some(SendRefusal::Other(KEPT.into())),
                ..Sent::refused(&id)
            })?))
        }
        "rename_agent" => {
            bail!("named_in_file: its project's vendetta.toml names it; rename it there")
        }
        "resume_agent" => {
            control.require_owner(method).context(
                "declared: its project's vendetta.toml runs it; the owner starts it from the chooser or the app (start_declared)",
            )?;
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

/// A prompt for a sandbox agent as the agent gets it: no line of its own text
/// can pass for the worker's sender line, and in a shared conversation the
/// worker's line comes first, naming who sent it (docs/protocol.md, "Who
/// sent a prompt"). A slash command's first line goes as typed, the rest
/// escaped.
fn attributed(links: &Links, target: &Target, origin: &Value, prompt: &str) -> String {
    use vendetta_protocol::sharing::{Sender, escape_sender_lines, with_sender};
    if prompt.trim_start().starts_with('/') {
        return command_escaped(prompt);
    }
    let escaped = escape_sender_lines(prompt);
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
        return escaped;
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
    with_sender(&sender, prompt).unwrap_or(escaped)
}

/// A slash command as typed on its first line, every line after escaped:
/// no sender line goes before a command, so none may pass for one after it.
pub(super) fn command_escaped(prompt: &str) -> String {
    match prompt.find(vendetta_protocol::sharing::LINE_BREAKS) {
        Some(at) => format!(
            "{}{}",
            &prompt[..at],
            vendetta_protocol::sharing::escape_sender_lines(&prompt[at..])
        ),
        None => prompt.to_owned(),
    }
}
