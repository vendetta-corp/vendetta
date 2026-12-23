//! Host attach-pane discovery, reaping stale clients, and focusing sandbox agents.

use super::{Handle, Target, link};
use crate::people::remote::text;
use crate::people::sandboxes::ATTACH_ENV;
use crate::people::sandboxes::link::{Link, Links};
use crate::people::sandboxes::provisioner::Runtime;
use crate::people::sandboxes::report::Op;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use vendetta_protocol::rpc::people as wire;
use vendetta_protocol::{process_identity, sandbox_identity, sandbox_key};

/// The host panes attached to a sandbox's tmux, each with its attach tag:
/// panes whose process is the runtime's attach for that container.
fn attach_panes(
    control: &mut dyn Handle,
    link: &Link,
) -> Vec<(vendetta_agents::terminals::terminal::Pane, String)> {
    let container = link.sandbox.container.as_bytes();
    // The provisioner keeps the tag as the end of one argument (docs/plugins.md).
    let marker = format!("{}=", ATTACH_ENV);
    let Ok(panes) = control.host_panes() else {
        return Vec::new();
    };
    let processes = control.scanned_processes();
    // Each pane's command line, read again only once its process runs
    // something else (an exec renames it): every listing looks at every
    // pane, once for each sandbox.
    type Lines = std::collections::HashMap<u32, (String, Vec<u8>)>;
    vendetta_instance::instance_local! {
        static LINES: std::sync::Mutex<Option<Lines>> = std::sync::Mutex::new(None);
    }
    let mut lines = LINES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let lines = lines.get_or_insert_with(Lines::new);
    lines.retain(|pid, _| panes.iter().any(|pane| pane.pid == *pid));
    panes
        .iter()
        .filter(|pane| !pane.dead)
        .filter_map(|pane| {
            let name = processes
                .as_ref()
                .and_then(|processes| processes.get(&pane.pid))
                .map(|(_, name)| name.clone());
            let command_line = match (&name, lines.get(&pane.pid)) {
                (Some(name), Some((known, line))) if known == name => line.clone(),
                _ => {
                    let line =
                        vendetta_protocol_rt::process::command_line(pane.pid).unwrap_or_default();
                    if let Some(name) = name {
                        lines.insert(pane.pid, (name, line.clone()));
                    }
                    line
                }
            };
            let arguments: Vec<&[u8]> = command_line.split(|byte| *byte == 0).collect();
            let tag = arguments
                .iter()
                .find_map(|argument| after(argument, marker.as_bytes()))?;
            (arguments.contains(&container) && arguments.contains(&b"attach-session".as_slice()))
                .then(|| (pane.clone(), String::from_utf8_lossy(tag).into_owned()))
        })
        .collect()
}

/// What follows `marker` in `argument`.
fn after<'a>(argument: &'a [u8], marker: &[u8]) -> Option<&'a [u8]> {
    argument
        .windows(marker.len())
        .position(|window| window == marker)
        .map(|at| &argument[at + marker.len()..])
}

pub(super) fn attach_pane(
    control: &mut dyn Handle,
    link: &Link,
) -> Option<vendetta_agents::terminals::terminal::Pane> {
    // A person's link sees no host pane, so it never scans the terminals for one.
    if control.is_sandboxes_only() {
        return None;
    }
    attach_panes(control, link)
        .into_iter()
        .next()
        .map(|(pane, _)| pane)
}

/// Detaches the sandbox's tmux clients no host pane shows any more.
fn reap(control: &mut dyn Handle, link: &Link) {
    // An attached sandbox's tmux clients are its host's too: theirs to reap.
    // Ours end with their SSH connection.
    if link.sandbox.attached {
        return;
    }
    let keep = attach_panes(control, link)
        .into_iter()
        .map(|(_, tag)| tag)
        .collect();
    let _ = link.op(Op::Reap { keep });
}

/// Makes sure the host project's Agents window has an attach pane, as the host
/// shows it now: a write's scans are always fresh.
pub(super) fn ensure_attach(
    control: &mut dyn Handle,
    links: &Links,
    link: &Link,
) -> Result<(vendetta_agents::terminals::terminal::Pane, bool)> {
    if let Some(pane) = attach_pane(control, link) {
        return Ok((pane, false));
    }
    let name = link.sandbox.name.clone();
    link.op(Op::Attach {
        session: name.clone(),
    })?;
    let runtime = Runtime::for_sandbox(&links.settings()?, &link.sandbox)?;
    // Unique, so the reaper tells this pane's client from a dead pane's.
    let pending = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let attach = runtime.attach_command(&link.sandbox.container, &pending, &name)?;
    // Wrapped, so the pane outlives the sandbox stopping: a session it is the
    // only pane of, and its client, stay (`attach.rs`).
    let program = std::env::current_exe()?;
    let program = program.to_string_lossy();
    let program = program.trim_end_matches(" (deleted)");
    let mut command = vec![program.to_owned(), "sandbox".into(), "attach-pane".into()];
    command.extend([name.clone(), "--".into()]);
    command.extend(attach);
    let arguments: Vec<&str> = command.iter().map(String::as_str).collect();
    let state = vendetta_protocol_rt::state_directory();
    control.place_attach(&state.display().to_string(), &name, &arguments)?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(pane) = attach_pane(control, link) {
            return Ok((pane, true));
        }
        ensure!(
            std::time::Instant::now() < deadline,
            "The attach pane did not start"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub(super) fn focus(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    args: wire::FocusSandboxAgent,
) -> Result<Value> {
    control.require_not_agent("focus_sandbox_agent")?;
    let target = match args.id.as_ref() {
        Some(id) => control.sandbox_handles().get(id.as_str()).cloned(),
        None => None,
    };
    let target = match (target, args.process_key.as_deref()) {
        (Some(target), _) if !target.history => target,
        (None, Some(key)) => {
            let (name, inner) = sandbox_identity(key).context("Not a sandbox agent")?;
            ensure!(
                process_identity(inner).is_some(),
                "Not a sandbox agent's process key"
            );
            Target {
                sandbox: name.into(),
                key: inner.into(),
                history: false,
            }
        }
        _ => bail!("Not a sandbox agent"),
    };
    let link = link(links, &target.sandbox)?;
    let listing = link.call("list_agents", json!({}), Duration::from_secs(30))?;
    let agent = listing["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|agent| text(agent, "process_key") == target.key)
        .cloned()
        .context("Agent closed or restarted; refresh list_agents")?;
    let (pane, created) = ensure_attach(control, links, &link)?;
    link.op(Op::Focus {
        pane: text(&agent, "pane").to_owned(),
    })?;
    reap(control, &link);
    let process_key = sandbox_key(&target.sandbox, &target.key).unwrap_or_default();
    let id = control.sandbox_handle(target);
    Ok(serde_json::to_value(wire::SandboxAgentFocused {
        id,
        process_key,
        host_pane: pane.id,
        tmux_session_id: pane.session,
        window: pane.window,
        window_index: pane.window_index,
        created,
    })?)
}
