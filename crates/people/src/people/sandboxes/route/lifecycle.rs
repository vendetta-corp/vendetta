//! Sandbox agent creation, Master startup, resuming, and history deletion.

use super::attach::ensure_attach;
use super::forward::{forward, forward_raw};
use super::listings::{
    ENTRY_SERVER, is_master_folder, keep_harnesses, kept_harnesses, sandbox_history,
};
use super::{Handle, Target, host_key, id_target, link, timeout, unwrap_key, wrap};
use crate::people::handle::write_words;
use crate::people::remote::text;
use crate::people::sandboxes::link::{Link, Links};
use crate::people::sandboxes::report::Op;
use crate::people::sandboxes::{
    CHATS_SANDBOX, chats_folder, clone_of, in_chat_folder, is_chats, master_folder,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{os::unix::fs::DirBuilderExt, sync::Arc, time::Duration};
use vendetta_protocol::rpc::deletions::{
    DeleteHistory, HistoryDeleted, HistoryDeletionPlan, HistoryPlan,
};
use vendetta_protocol::rpc::people as wire;
use vendetta_protocol::sandbox_key;

/// The sandbox project a launch names, if any.
fn sandbox_project(links: &Arc<Links>, args: &Value) -> Option<Arc<Link>> {
    let project = text(args, "project");
    if !project.is_empty() {
        return links.get_fresh(project);
    }
    let cwd = text(args, "cwd");
    links.all().into_iter().find(|link| {
        !cwd.is_empty()
            && (std::path::Path::new(cwd).starts_with(&link.sandbox.clone)
                || std::path::Path::new(cwd) == link.sandbox.repo)
    })
}

/// What a sandbox's agent cannot start with, refused before the sandbox starts.
pub(super) fn refuse_in_sandbox(args: &Value) -> Result<()> {
    // As a chat's send refuses them: the files are on this host.
    ensure!(
        args["files"] != true,
        "Documents cannot reach an agent in a project sandbox yet. Nothing was started."
    );
    ensure!(
        !matches!(text(args, "placement"), "terminal"),
        "sandbox_unsupported: a sandbox's agents run in its tmux, never placement terminal"
    );
    ensure!(
        args.get("session_profile").is_none_or(Value::is_null),
        "sandbox_unsupported: session profiles stay on the host"
    );
    Ok(())
}

/// A person's launch with neither a project nor a cwd, or naming Chats, goes
/// to their Chats sandbox.
pub(super) fn chats_target(args: &Value, person: bool) -> Value {
    let mut args = args.clone();
    let project = text(&args, "project");
    if person
        && ((project.is_empty() && text(&args, "cwd").is_empty())
            || project.eq_ignore_ascii_case(vendetta_protocol::CHATS))
    {
        args["project"] = json!(CHATS_SANDBOX);
    }
    args
}

/// Where an agent starts in a Chats sandbox: the Master's folder as given,
/// a chat folder as given, else a new chat folder in its clone.
pub(super) fn chats_cwd(clone: &std::path::Path, cwd: &str, name: Option<&str>) -> Result<String> {
    let path = std::path::Path::new(cwd);
    if is_master_folder(clone, cwd) {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .context("Create the Master's folder")?;
        return Ok(cwd.to_owned());
    }
    if in_chat_folder(clone, path) && path.is_dir() {
        return Ok(cwd.to_owned());
    }
    vendetta_agents::agents::chats::new_folder_in(&chats_folder(clone), name)
}

/// The first of `candidates` rules allow on sandbox `name` with `login`;
/// refused as the first is when none is.
fn allowed(
    name: &str,
    mut candidates: impl Iterator<Item = String>,
    login: Option<vendetta_protocol::rpc::launch::LoginPick>,
) -> Result<String> {
    let above = crate::people::above::above();
    let first = candidates.next().context("no harness to start")?;
    let refused = match above.check_start(name, &first, login) {
        Ok(()) => return Ok(first),
        Err(refused) => refused,
    };
    candidates
        .find(|id| *id != first && above.check_start(name, id, login).is_ok())
        .ok_or(refused)
}

/// Those of `harnesses` made for sandboxes.
fn made_for_sandboxes(harnesses: Vec<String>) -> impl Iterator<Item = String> {
    harnesses.into_iter().filter(|id| {
        vendetta_base::harnesses::get(id).is_some_and(|harness| {
            harness
                .declaration
                .has(vendetta_protocol::Capability::Sandboxes)
        })
    })
}

/// Those a start naming none may take in a sandbox whose image has
/// `harnesses`: the ones made for sandboxes, `default` first; `default` alone
/// where none of them has a login there.
fn startable(
    sandbox: &crate::people::sandboxes::Sandbox,
    harnesses: Vec<String>,
    default: String,
) -> Vec<String> {
    let mut made: Vec<String> = made_for_sandboxes(harnesses).collect();
    made.sort_by_key(|id| *id != default);
    if !made
        .iter()
        .any(|id| crate::people::sandboxes::login_missing(sandbox, id).is_none())
    {
        made.insert(0, default);
    }
    made
}

pub(super) fn create(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    args: &Value,
) -> Result<Option<Value>> {
    let args = &chats_target(args, vendetta_base::settings::person::is_person());
    let Some(link) = sandbox_project(links, args) else {
        ensure!(
            text(args, "project") != CHATS_SANDBOX,
            "contained: you have no Chats yet; start agents in one of your sandbox projects"
        );
        return Ok(None);
    };
    let name = link.sandbox.name.clone();
    let chats = is_chats(&name);
    refuse_in_sandbox(args)?;
    // The Master starts in its folder only while they have one, and once.
    if chats && is_master_folder(&link.sandbox.clone, text(args, "cwd")) {
        ensure!(
            vendetta_agents::agents::master_start::on(),
            "Your Master is off: nothing starts in its folder"
        );
        ensure!(args["ephemeral"] != true, "The Master is never ephemeral");
        ensure!(
            !link
                .snapshot()
                .agents
                .iter()
                .any(|agent| is_master_folder(&link.sandbox.clone, text(agent, "cwd"))),
            "Your Master already runs in Chats"
        );
    }
    if let Some(members) = args["members"].as_array()
        && !members.is_empty()
    {
        for member in members {
            unwrap_key(&name, member.as_str().unwrap_or_default())?;
        }
    }
    // Placement rules, also for a check, before anything starts: with the
    // harness it names, else the one a running sandbox would take; a stopped
    // one, while any its image had when it last ran may start there, and one
    // that never ran on its image, while its default or any harness made for
    // sandboxes may.
    let login: Option<vendetta_protocol::rpc::launch::LoginPick> = match &args["login"] {
        Value::Null => None,
        value => Some(serde_json::from_value(value.clone()).context("login")?),
    };
    let known = match args["provider"].as_str() {
        Some(provider) => Some(provider.to_owned()),
        None => {
            // Just after the worker starts, not read yet.
            link.settle(Duration::from_secs(5));
            vendetta_agents::agents::harnesses::default_provider()
                .ok()
                .and_then(|default| link.sandbox_provider(default.as_ref()))
        }
    };
    match &known {
        Some(provider) => crate::people::above::above().check_start(&name, provider, login)?,
        None => {
            let default = vendetta_agents::agents::harnesses::default_provider()?.to_string();
            let candidates = match kept_harnesses(&link) {
                Some(kept) => startable(&link.sandbox, kept, default),
                None => {
                    let launchable = vendetta_base::harnesses::launchable()
                        .map(|harness| harness.id().to_string())
                        .collect();
                    std::iter::once(default)
                        .chain(made_for_sandboxes(launchable))
                        .collect()
                }
            };
            allowed(&name, candidates.into_iter(), login)?;
        }
    }
    if args["check_only"] == true {
        return Ok(Some(json!({"checked": true, "sandbox": name})));
    }
    let link = links.start_sandbox(&name)?;
    keep_harnesses(&link);
    // Unnamed: the default when the image runs it in sandboxes, else the
    // image's first harness made for sandboxes, else the default.
    let fallback = || -> Result<String> {
        let default = vendetta_agents::agents::harnesses::default_provider()?.to_string();
        Ok(link.sandbox_provider(&default).unwrap_or(default))
    };
    // Started for a create naming none: the first of those its image runs
    // that rules allow there.
    let provider = &match args["provider"].as_str() {
        Some(provider) => provider.to_owned(),
        None if known.is_some() => fallback()?,
        None => {
            let made = made_for_sandboxes(link.providers());
            allowed(&name, std::iter::once(fallback()?).chain(made), login)?
        }
    };
    let provider = provider.as_str();
    ensure!(
        link.providers().iter().any(|known| known == provider),
        "sandbox_unsupported: the sandbox's image has no {provider}"
    );
    let mut forwarded = args.clone();
    write_words(control, &mut forwarded, "prompt")?;
    // A host agent's agent joins its team here, muted, with its team's model
    // and effort, as one it starts on the host does: the host relays its turns.
    // A manager of the sandbox's own leads it there; one on another worker
    // leads it from the teams this host shares.
    let caller = control.creator()?;
    let manager = match control.create_manager(args)? {
        Some(manager)
            if host_key(&manager) || vendetta_protocol::worker_identity(&manager).is_some() =>
        {
            if let Some(map) = forwarded.as_object_mut() {
                map.remove("managed_by");
            }
            Some(manager)
        }
        Some(manager) if args["managed_by"].is_string() => {
            forwarded["managed_by"] = json!(unwrap_key(&name, &manager)?);
            None
        }
        _ => None,
    };
    if let Some(manager) = &manager {
        let chosen = vendetta_agents::agents::harnesses::Choice {
            model: forwarded["model"].as_str().map(str::to_owned),
            effort: forwarded["effort"].as_str().map(str::to_owned),
        };
        let teams = vendetta_agents::agents::teams::current();
        let choice = vendetta_agents::agents::harnesses::team_choice(
            provider,
            chosen,
            teams.choice(manager, provider),
            forwarded["project"].as_str().filter(|p| !p.is_empty()),
        );
        forwarded["provider"] = json!(provider);
        forwarded["model"] = json!(choice.model);
        forwarded["effort"] = json!(choice.effort);
    }
    let cwd = std::path::Path::new(text(args, "cwd"));
    if chats {
        forwarded["cwd"] = json!(chats_cwd(
            &link.sandbox.clone,
            text(args, "cwd"),
            args["name"].as_str()
        )?);
    } else if !cwd.starts_with(&link.sandbox.clone) {
        forwarded["cwd"] = json!(link.sandbox.clone);
    }
    forwarded["project"] = json!(name);
    if let Some(members) = forwarded.get_mut("members").and_then(Value::as_array_mut) {
        for member in members {
            if let Value::String(key) = member {
                *key = unwrap_key(&name, key)?.to_owned();
            }
        }
    }
    let _ = link.op(Op::Attach {
        session: name.clone(),
    });
    // In the host manager's team from its start: until the sandbox answers,
    // an agent new there since now is the one joining.
    let joining = manager.as_deref().map(|manager| {
        let mut before: Vec<Value> = link.snapshot().agents.clone();
        for agent in &mut before {
            wrap(&name, agent);
        }
        let before = before
            .iter()
            .filter_map(|agent| agent["process_key"].as_str().map(str::to_owned))
            .collect();
        vendetta_agents::agents::joining::begin_in_sandbox(manager, &name, before)
    });
    let mut receipt = link.call(
        "create_agent",
        forwarded.clone(),
        timeout("create_agent", &forwarded),
    )?;
    wrap(&name, &mut receipt);
    if let (Some(joining), Some(key)) = (&joining, receipt["process_key"].as_str()) {
        joining.keyed(key);
    }
    if chats {
        receipt["project"] = json!(vendetta_protocol::CHATS);
    }
    host_receipt(control, links, &link, &mut receipt);
    if let (Some(manager), Some(key)) = (manager, receipt["process_key"].as_str()) {
        let key = key.to_owned();
        join_host_team(&manager, &key, &mut receipt);
        drop(joining);
        if receipt["team"] == true {
            control.tell_new_member(&manager, &key, caller.as_deref());
        }
    }
    Ok(Some(receipt))
}

/// Puts sandbox agent `key` in host `manager`'s team, muted, and says so in
/// `receipt`, as the fleet's route does for another worker's agent.
fn join_host_team(manager: &str, key: &str, receipt: &mut Value) {
    let key = [key.to_owned()];
    let joined = vendetta_agents::agents::teams::update(|teams| teams.assign(manager, &key));
    let muted = joined.is_ok()
        && vendetta_agents::agents::mutes::update(|mutes| {
            vendetta_agents::agents::mutes::set(mutes, &key, true)
        })
        .is_ok();
    receipt["team"] = json!(joined.is_ok());
    receipt["muted"] = json!(muted);
    if let Err(error) = joined {
        receipt["team_error"] = json!(format!("{error:#}"));
    }
}

/// A person's `start_master`: their Master, in its folder in their Chats
/// sandbox, with `[master.start]`'s harness.
pub(super) fn start_master(
    control: &mut dyn Handle,
    links: &Arc<Links>,
) -> Result<wire::MasterStarted> {
    let start = vendetta_agents::agents::master_start::start()?;
    ensure!(
        start.command.is_empty() && start.arguments.is_empty(),
        "sandbox_unsupported: a person's Master starts with a harness, not a command or arguments"
    );
    let state = vendetta_protocol_rt::state_directory();
    let folder = master_folder(&clone_of(&state, CHATS_SANDBOX));
    let args = json!({
        "project": CHATS_SANDBOX,
        "cwd": folder,
        "name": vendetta_agents::agents::listed::MASTER,
        "provider": start.harness,
    });
    let mut receipt =
        create(control, links, &args)?.context("contained: you have no Chats yet, so no Master")?;
    receipt["created"] = json!(true);
    Ok(serde_json::from_value(receipt)?)
}

/// A launch receipt from a sandbox, made to navigate on the host: `target`,
/// `server_key`, and `pane` name the host's attach pane (empty without
/// one), and `sandbox` keeps the sandbox's own target and pane.
fn host_receipt(control: &mut dyn Handle, links: &Links, link: &Link, receipt: &mut Value) {
    let target = text(receipt, "target").to_owned();
    let pane = target
        .rsplit_once('.')
        .map(|(_, pane)| pane)
        .filter(|pane| {
            pane.strip_prefix('%')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .map(str::to_owned);
    let attached = ensure_attach(control, links, link)
        .ok()
        .map(|(pane, _)| pane);
    receipt["sandbox"] = json!({"name": link.sandbox.name, "state": "running",
        "target": target, "pane": pane,
        "host_pane": attached.as_ref().map(|pane| pane.id.clone())});
    match attached {
        Some(attach) => {
            receipt["target"] = json!(format!(
                "{}:{}.{}",
                attach.session, attach.window, attach.id
            ));
            receipt["server_key"] = json!(control.server_key().unwrap_or_default());
            receipt["tmux_session_id"] = json!(attach.session);
            receipt["window"] = json!(attach.window);
            receipt["pane"] = json!(attach.id);
        }
        None => {
            for field in ["target", "server_key", "tmux_session_id", "window", "pane"] {
                receipt[field] = json!("");
            }
        }
    }
    receipt["launch_token"] = Value::Null;
}

/// A Master that is off is never resumed: its conversations stay history.
fn refuse_master_off(links: &Arc<Links>, target: &Target) -> Result<()> {
    if !is_chats(&target.sandbox) || vendetta_agents::agents::master_start::on() {
        return Ok(());
    }
    let Some(link) = links.get(&target.sandbox) else {
        return Ok(());
    };
    let (_, entries) = sandbox_history(&link, 2000);
    let master = entries.iter().any(|entry| {
        text(entry, "conversation_key") == target.key
            && is_master_folder(&link.sandbox.clone, text(entry, "cwd"))
    });
    ensure!(
        !master,
        "Your Master is off: its conversations stay in your history"
    );
    Ok(())
}

/// The process a sandbox's history names last for `conversation`, one of its
/// own keys, and whether that one exited.
fn last_process(link: &Link, conversation: &str) -> Option<(String, bool)> {
    let asked = json!({"conversation_key": conversation});
    let history = link
        .call("list_history", asked, Duration::from_secs(30))
        .ok()?;
    let entry = history["entries"]
        .as_array()?
        .iter()
        .find(|entry| text(entry, "conversation_key") == conversation)?;
    Some((
        text(entry, "process_key").to_owned(),
        entry["exited"] == true,
    ))
}

/// The process that runs `conversation` after its resume, once the sandbox
/// lists it, or its history has it as ended: one that ended between two
/// listings, as one the owner stops at once does, is in none. `before` is the
/// process that ran it until then.
pub(in crate::people::sandboxes) fn resumed_process(
    link: &Link,
    conversation: &str,
    before: Option<&str>,
) -> Option<String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(listing) = link.call("list_agents", json!({}), Duration::from_secs(30))
            && let Some(agent) = listing["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|agent| text(agent, "conversation_key") == conversation)
        {
            return Some(text(agent, "process_key").to_owned());
        }
        if let Some(before) = before
            && let Some((process, true)) = last_process(link, conversation)
            && process != before
        {
            return Some(process);
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

pub(super) fn resume(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    target: &Target,
    args: &Value,
) -> Result<Value> {
    ensure!(
        target.history,
        "Unknown history handle; call list_history first"
    );
    refuse_master_off(links, target)?;
    // Placement rules on the sandbox, for its harness.
    if let Some(provider) = vendetta_protocol::key_provider(&target.key) {
        crate::people::above::above().check_start(&target.sandbox, provider, None)?;
    }
    let link = links.start_sandbox(&target.sandbox)?;
    let before = last_process(&link, &target.key).map(|(process, _)| process);
    let mut receipt = forward(links, target, "resume_agent", args.clone())?;
    let name = target.sandbox.clone();
    let process = resumed_process(&link, &target.key, before.as_deref());
    host_receipt(control, links, &link, &mut receipt);
    receipt["process_key"] = match process.as_deref().and_then(|key| sandbox_key(&name, key)) {
        Some(key) => json!(key),
        None => Value::Null,
    };
    receipt["conversation_key"] = json!(sandbox_key(&name, &target.key));
    Ok(receipt)
}

/// A sandbox conversation's deletion plan: the sandbox's own, and the host's
/// topics and chats bound to its wrapped keys.
pub(super) fn plan_deletion(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    args: &Value,
) -> Result<Option<Value>> {
    let Some(target) = id_target(control, args)? else {
        return Ok(None);
    };
    ensure!(
        target.history,
        "Unknown history handle; call list_history first"
    );
    // The sandbox's plan goes back to it as it came; the rest is wrapped.
    let mut inner = forward_raw(links, &target, "plan_history_deletion", args.clone())?;
    let inner_plan = inner["plan"].take();
    wrap(&target.sandbox, &mut inner);
    inner["plan"] = inner_plan;
    let entry = sandbox_entry(&target.sandbox, &inner["plan"]["entries"][0][0])?;
    let host = vendetta_agents::agents::deletion::exited(&control.server_key()?, entry)?;
    let topics: Vec<_> = host.entries[0]
        .1
        .iter()
        .filter_map(|topic| host.place(topic))
        .cloned()
        .collect();
    let inner_plan = inner["plan"].take();
    inner["plan"] = serde_json::to_value(HistoryPlan::Sandbox {
        sandbox: target.sandbox.clone(),
        inner: inner_plan,
        host,
    })?;
    inner["topics"] = serde_json::to_value(topics)?;
    let planned: HistoryDeletionPlan =
        serde_json::from_value(inner).context("The sandbox's deletion plan is malformed")?;
    Ok(Some(serde_json::to_value(planned)?))
}

/// The sandbox's history entry as the host's deletion path takes it: its
/// `server` marks the sandbox, so its keys are wrapped and its process is
/// never looked for in the host's /proc.
fn sandbox_entry(name: &str, entry: &Value) -> Result<vendetta_agents::agents::history::Entry> {
    let mut entry: vendetta_agents::agents::history::Entry = serde_json::from_value(entry.clone())
        .context("The sandbox's history entry is malformed")?;
    entry.server = format!("{ENTRY_SERVER}{name}");
    entry.exited = true;
    Ok(entry)
}

pub(super) fn delete_history(
    control: &mut dyn Handle,
    links: &Arc<Links>,
    args: &Value,
) -> Result<Option<Value>> {
    let args: DeleteHistory = serde_json::from_value(args.clone())?;
    let Some(name) = args.plan["sandbox"].as_str() else {
        return Ok(None);
    };
    control.require_owner("delete_history")?;
    let host: vendetta_agents::agents::deletion::Deletion =
        serde_json::from_value(args.plan["host"].clone()).context("Invalid deletion plan")?;
    ensure!(
        host.only_one_conversation(),
        "A history deletion deletes one exited conversation"
    );
    let entry = sandbox_entry(name, &args.plan["inner"]["entries"][0][0])?;
    ensure!(
        serde_json::to_value(&host.entries[0].0)? == serde_json::to_value(&entry)?,
        "The deletion plan does not match its sandbox's entry"
    );
    // The host's part must still be what the owner confirmed before the
    // sandbox deletes anything.
    let fresh = vendetta_agents::agents::deletion::exited(&control.server_key()?, entry)?;
    ensure!(
        serde_json::to_value(&fresh)? == serde_json::to_value(&host)?,
        "This conversation or its chats changed; review the deletion again"
    );
    let result = link(links, name)?.call(
        "delete_history",
        serde_json::to_value(DeleteHistory {
            plan: args.plan["inner"].clone(),
        })?,
        Duration::from_secs(60),
    )?;
    let deleted: HistoryDeleted = serde_json::from_value(result)?;
    control.carry_out_deletion(&fresh)?;
    // Its history shows the deletion at once, not at the next refresh.
    if let Ok(sandbox) = link(links, name) {
        sandbox.refresh_now(links);
    }
    Ok(Some(serde_json::to_value(deleted)?))
}
