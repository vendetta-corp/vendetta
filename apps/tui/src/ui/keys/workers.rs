//! Background worker RPC helpers for stopping, restarting, marking, and team updates.

use super::super::*;
use crate::sandboxes_ui::refusal;
use vendetta_protocol::rpc::teams::{AssignAgents, KeepAgents, MuteAgents, ReleaseAgents};

/// Stops each agent through the core's guarded shutdown, the same one the app
/// and Telegram use: exact identity, no open question or approval, one SIGTERM,
/// and confirmed exit. Nothing is retried.
pub(super) fn stop_agents(
    terminals: &Terminals,
    targets: Vec<StopTarget>,
) -> mpsc::Receiver<(bool, String)> {
    let socket = terminals.socket().to_path_buf();
    crate::background(move || {
        let result = (|| -> Result<(bool, String)> {
            let control = crate::server::shared(&socket)?;
            let listed = control.call("list_agents", serde_json::json!({}))?;
            // Record restorable metadata before any process exits.
            control.call("list_history", serde_json::json!({}))?;
            let (mut stopped, mut skipped, mut uncertain) = (0, Vec::new(), Vec::new());
            let (mut forced, mut still, mut continues) = (0, Vec::new(), Vec::new());
            for target in &targets {
                let name = if target.title.is_empty() {
                    target.provider.clone()
                } else {
                    clean(&target.title)
                };
                let Some(id) = listed_id(&listed, target) else {
                    skipped.push(name);
                    continue;
                };
                // One a Stop did not end: SIGKILL to that same process.
                if target.stopping_ms.is_some() {
                    match control.call("kill_agent", serde_json::json!({"id": id})) {
                        Ok(receipt) if receipt["killed"] == true => forced += 1,
                        Ok(_) => skipped.push(name),
                        Err(_) => uncertain.push(name),
                    }
                    continue;
                }
                match control.call(
                    "close_agent",
                    serde_json::json!({"id": id, "guard_state": true}),
                ) {
                    Ok(receipt) if receipt["terminated"] == true || receipt["stopping"] == true => {
                        if let Some(why) = receipt["continues"].as_str() {
                            continues.push(format!("{name}: {why}"));
                        }
                        if receipt["terminated"] == true {
                            stopped += 1;
                        } else {
                            still.push(name);
                        }
                    }
                    Ok(_) => skipped.push(name),
                    Err(_) => uncertain.push(name),
                }
            }
            let mut message = if forced > 0 && stopped == 0 {
                format!(
                    "Force stopped {forced} agent{}; conversations stay in history.",
                    if forced == 1 { "" } else { "s" }
                )
            } else {
                format!(
                    "Stopped {} agent{}; conversations stay in history.",
                    stopped + forced,
                    if stopped + forced == 1 { "" } else { "s" }
                )
            };
            if !still.is_empty() {
                message.push_str(&format!(
                    " Still stopping: {}; force stop is offered {} s after the Stop.",
                    still.join(", "),
                    vendetta_kit::stop::FORCE_STOP_AFTER_MS / 1000
                ));
            }
            for why in &continues {
                message.push_str(&format!(" {why}"));
            }
            if !skipped.is_empty() {
                message.push_str(&format!(
                    " Left running (question, approval, or changed): {}.",
                    skipped.join(", ")
                ));
            }
            if !uncertain.is_empty() {
                message.push_str(&format!(
                    " Outcome unknown, check before retrying: {}.",
                    uncertain.join(", ")
                ));
            }
            Ok((
                skipped.is_empty() && uncertain.is_empty() && still.is_empty(),
                message,
            ))
        })();
        result.unwrap_or_else(|error| (false, format!("Stop failed: {error:#}")))
    })
}

/// The worker's id for `target` in `list_agents`, while it is still the same
/// process.
fn listed_id(listed: &serde_json::Value, target: &StopTarget) -> Option<String> {
    let id = listed["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|agent| match &target.process_key {
            // A sandbox agent, by its key; its sandbox's worker pins it.
            Some(key) => agent["process_key"] == key.as_str(),
            None => agent["pid"] == target.pid && agent["provider"] == target.provider.as_str(),
        })
        .and_then(|agent| agent["id"].as_str().map(str::to_owned));
    id.filter(|_| {
        target.process_key.is_some()
            || vendetta_ui_common::process::process_start(target.pid) == target.start
    })
}

/// Restarts one agent through the worker's `restart_agent`: its exact process
/// stops and its conversation resumes on the installed build, or switches
/// between headless and a terminal when `headless` is set. Never retried.
pub(super) fn restart_agent(
    terminals: &Terminals,
    target: StopTarget,
    force: bool,
    headless: Option<bool>,
) -> mpsc::Receiver<Restarted> {
    let socket = terminals.socket().to_path_buf();
    crate::background(move || {
        let name = target_name(&target);
        let result = (|| -> Result<Restarted> {
            let control = crate::server::shared(&socket)?;
            let listed = control.call("list_agents", serde_json::json!({}))?;
            let Some(id) = listed_id(&listed, &target) else {
                return Ok(Restarted::Failed(format!("{name} is no longer running.")));
            };
            let reply = match control.request(&vendetta_protocol::rpc::agents::RestartAgent {
                id,
                force,
                headless,
                login: None,
            }) {
                Ok(reply) => reply,
                Err(error) if !vendetta_protocol_rt::may_have_run(&error) => {
                    return Ok(Restarted::Failed(restart_rpc_refusal(
                        &name, &target, &error,
                    )));
                }
                Err(error) => return Err(error),
            };
            Ok(restart_outcome(&reply, target, force, headless))
        })();
        result.unwrap_or_else(|error| {
            Restarted::Failed(format!(
                "Restart of {name}: outcome unknown, check before retrying: {error:#}"
            ))
        })
    })
}

/// An RPC error the worker answered on `restart_agent` (not a lost connection):
/// an older worker refusing `headless` gets `runs_older`; any other keeps its
/// words without its leading code.
pub(in crate::ui) fn restart_rpc_refusal(
    name: &str,
    target: &StopTarget,
    error: &anyhow::Error,
) -> String {
    let said = error.to_string();
    if said.contains("unknown field `headless`") {
        let where_it_runs = target
            .process_key
            .as_deref()
            .and_then(vendetta_protocol::worker_identity)
            .map_or_else(
                || "this computer".to_owned(),
                |(id, _)| format!("computer {id}"),
            );
        return vendetta_protocol::rpc::launch::runs_older(&where_it_runs);
    }
    let clean = said
        .split_once(": ")
        .map_or(said.as_str(), |(_, rest)| rest)
        .trim();
    if clean.is_empty() {
        format!("{name} was not restarted.")
    } else {
        format!("{name} was not restarted: {clean}")
    }
}

/// What `restart_agent`'s reply means for `target`: a busy refusal asks to
/// force it; another says why, without its code.
pub(in crate::ui) fn restart_outcome(
    reply: &vendetta_protocol::rpc::agents::Restarted,
    target: StopTarget,
    force: bool,
    headless: Option<bool>,
) -> Restarted {
    let name = target_name(&target);
    if reply.restarted {
        let resending = reply.resending.unwrap_or(0);
        let base = match headless {
            Some(true) => format!("{name} goes on headless"),
            Some(false) => format!("{name} goes on in a terminal"),
            None => format!("Restarted {name} on the installed build"),
        };
        let mut done = match resending {
            0 => format!("{base}."),
            1 => format!("{base}; it gets its pending message again."),
            n => format!("{base}; it gets its {n} pending messages again."),
        };
        if let Some(why) = &reply.continues {
            done += &format!(" {why}");
        }
        return Restarted::Done(done);
    }
    let reason = reply.reason.as_deref().unwrap_or_default();
    if !force && vendetta_kit::restart::offers_force(reason) {
        return Restarted::Busy(target, headless);
    }
    let said = reason
        .split_once(": ")
        .map_or(reason, |(_, said)| said)
        .trim();
    Restarted::Failed(if said.is_empty() {
        format!("{name} was not restarted.")
    } else {
        format!("{name} was not restarted: {said}")
    })
}

/// Puts `members` in `manager`'s team through the worker, which tells the
/// manager. Never retried: a lost connection leaves the outcome unknown.
pub(super) fn assign_team(
    socket: &std::path::Path,
    manager: TeamAgent,
    members: Vec<TeamAgent>,
) -> mpsc::Receiver<TeamOutcome> {
    let socket = socket.to_path_buf();
    crate::background(move || {
        let keys: Vec<String> = members.iter().map(|member| member.key.clone()).collect();
        crate::server::shared(&socket)
            .and_then(|server| {
                server.request(&AssignAgents {
                    manager: Some(manager.key.clone()),
                    members: keys,
                })
            })
            .map(|value| {
                let joined = value.members.len();
                let notice = match joined {
                    0 => format!("The tagged agents were already {}'s team.", manager.name),
                    1 => format!("{} now manages 1 more agent.", manager.name),
                    n => format!("{} now manages {n} more agents.", manager.name),
                };
                let warning = value
                    .notice_error
                    .filter(|_| !value.notified)
                    .map(|reason| format!("It was not told: {}.", reason.trim_end_matches('.')));
                (notice, warning)
            })
            .map_err(|error| {
                format!("Team change failed: {error:#}. Check the tree before trying again.")
            })
    })
}

pub(super) fn mark_agents(
    socket: &std::path::Path,
    mark: Mark,
    keys: Vec<String>,
    on: bool,
) -> mpsc::Receiver<MarkOutcome> {
    let socket = socket.to_path_buf();
    crate::background(move || {
        crate::server::shared(&socket)
            .and_then(|server| match mark {
                Mark::Mute => server
                    .request(&MuteAgents {
                        agents: keys,
                        muted: on,
                    })
                    .map(|value| (value.agents, value.muted)),
                Mark::Keep => server
                    .request(&KeepAgents {
                        agents: keys,
                        kept: on,
                    })
                    .map(|value| (value.agents, value.kept)),
            })
            .map_err(|error| format!("{}: {error:#}", mark.words().failed))
    })
}

/// Another worker's agents deleted there (`delete_agent`), one call each, an
/// exited one's as the history deletes its own: kept or leading a team alike.
/// One that is refused or fails ends none of the others; each is named with why,
/// a sandbox's refusal as its sentence: a reason code left in the message would
/// have the chooser show that sentence alone.
/// Never retried: a lost connection leaves that one's outcome unknown.
pub(super) fn delete_elsewhere(
    socket: &std::path::Path,
    agents: Vec<TeamAgent>,
) -> mpsc::Receiver<TeamOutcome> {
    let socket = socket.to_path_buf();
    crate::background(move || {
        let (mut deleted, mut continues, mut kept) = (Vec::new(), String::new(), Vec::new());
        let mut waiting = Vec::new();
        // Each worker takes its time, so on a connection of their own; one a
        // call failed on may still be busy with it, so the next gets another.
        let mut connection = None;
        for agent in &agents {
            let name = &agent.name;
            let mut args = serde_json::json!({"agent": agent.key});
            if agent.exited {
                args["exited"] = true.into();
            }
            let reply = connection
                .take()
                .map_or_else(|| crate::server::dedicated(&socket), Ok)
                .and_then(|server| {
                    let reply = server.call("delete_agent", args)?;
                    connection = Some(server);
                    Ok(reply)
                });
            match reply {
                Ok(reply) if reply["deleted"] == true => {
                    deleted.push(name.as_str());
                    if let Some(why) = reply["continues"].as_str() {
                        continues.push_str(&format!(" {name}: {why}"));
                    }
                }
                // Its computer is off: nothing is deleted yet.
                Ok(reply) if reply["deletion"].is_object() => {
                    waiting.push(vendetta_kit::launch::WaitingChat {
                        title: name.clone(),
                        computer: (reply["deletion"]["computer"].as_str()).map(str::to_owned),
                        kept: false,
                    });
                }
                Ok(reply) => {
                    let why = refusal(reply["reason"].as_str().unwrap_or("it was refused"));
                    let why = why.trim_end_matches('.');
                    kept.push(format!("{name} was not deleted: {why}."));
                }
                Err(error) => {
                    let error = format!("{error:#}");
                    let why = refusal(&error).trim_end_matches('.');
                    kept.push(format!(
                        "Deleting {name} failed: {why}. Check the tree before trying again."
                    ));
                }
            }
        }
        let waits = (!waiting.is_empty()).then(|| {
            let said = vendetta_kit::launch::deletion_outcome(&[], &waiting, &[]).text;
            format!("{}. Its chat takes it back.", said.trim_end_matches('.'))
        });
        if kept.is_empty() {
            let n = deleted.len();
            let s = if n == 1 { "" } else { "s" };
            let gone =
                (n > 0 || waits.is_none()).then(|| format!("Deleted {n} agent{s}.{continues}"));
            let said: Vec<_> = gone.into_iter().chain(waits).collect();
            return Ok((said.join(" "), None));
        }
        kept.extend(waits);
        let mut said = kept.join(" ");
        if !deleted.is_empty() {
            said.push_str(&format!(" Deleted: {}.{continues}", deleted.join(", ")));
        }
        Err(said)
    })
}

pub(super) fn release_team(
    socket: &std::path::Path,
    agents: Vec<TeamAgent>,
) -> mpsc::Receiver<TeamOutcome> {
    let socket = socket.to_path_buf();
    crate::background(move || {
        let keys: Vec<String> = agents.iter().map(|agent| agent.key.clone()).collect();
        crate::server::shared(&socket)
            .and_then(|server| {
                server.request(&ReleaseAgents {
                    agents: keys,
                    manager: None,
                })
            })
            .map(|value| {
                let plural = |n: usize| if n == 1 { "" } else { "s" };
                let (released, dismissed) = (value.released.len(), value.dismissed.len());
                let mut parts = Vec::new();
                if dismissed > 0 {
                    parts.push(format!("Dissolved {dismissed} team{}", plural(dismissed)));
                }
                if released > 0 || dismissed == 0 {
                    parts.push(format!(
                        "{released} agent{} left every team",
                        plural(released)
                    ));
                }
                let notice = format!("{}.", parts.join("; "));
                let warning = value
                    .notice_error
                    .filter(|_| !value.notified)
                    .map(|reason| {
                        format!("A manager was not told: {}.", reason.trim_end_matches('.'))
                    });
                (notice, warning)
            })
            .map_err(|error| {
                format!("Team change failed: {error:#}. Check the tree before trying again.")
            })
    })
}
