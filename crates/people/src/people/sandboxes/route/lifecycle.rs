//! Sandbox agent creation, Master startup, resuming, and history deletion.

use super::attach::ensure_attach;
use super::forward::{forward, forward_raw};
use super::listings::{ENTRY_SERVER, is_master_folder, sandbox_history};
use super::{Handle, Target, host_key, id_target, link, saved, timeout, unwrap_key, wrap};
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
use vendetta_protocol::rpc::{launch, people as wire};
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
        text(args, "placement") != "headless",
        "sandbox_unsupported: a sandbox's agents can't run without a terminal yet"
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
    // one, which says what it runs once started, while its default or any
    // harness made for sandboxes may start there.
    let login: Option<vendetta_protocol::rpc::launch::LoginPick> = match &args["login"] {
        Value::Null => None,
        value => Some(serde_json::from_value(value.clone()).context("login")?),
    };
    let known = match args["provider"].as_str() {
        Some(provider) => Some(provider.to_owned()),
        None => vendetta_agents::agents::harnesses::default_provider()
            .ok()
            .and_then(|default| link.sandbox_provider(default.as_ref())),
    };
    match &known {
        Some(provider) => crate::people::above::above().check_start(&name, provider, login)?,
        None => {
            let default = vendetta_agents::agents::harnesses::default_provider()?.to_string();
            let made = vendetta_base::harnesses::launchable()
                .filter(|harness| {
                    harness
                        .declaration
                        .has(vendetta_protocol::Capability::Sandboxes)
                })
                .map(|harness| harness.id().to_string());
            allowed(&name, std::iter::once(default).chain(made), login)?;
        }
    }
    if args["check_only"] == true {
        takes_chat(&link, args)?;
        let first = saved::save_first(control, &link, known.as_deref(), args)?;
        let mut checked = json!({"checked": true, "sandbox": name});
        if let Some(first) = first {
            checked["conversation_key"] = json!(first.conversation);
        }
        return Ok(Some(checked));
    }
    let link = links.start_sandbox(&name)?;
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
            let made = link.providers().into_iter().filter(|id| {
                vendetta_base::harnesses::get(id).is_some_and(|harness| {
                    harness
                        .declaration
                        .has(vendetta_protocol::Capability::Sandboxes)
                })
            });
            allowed(&name, std::iter::once(fallback()?).chain(made), login)?
        }
    };
    let provider = provider.as_str();
    ensure!(
        link.providers().iter().any(|known| known == provider),
        "sandbox_unsupported: the sandbox's image has no {provider}"
    );
    let mut forwarded = args.clone();
    // On the disk here before anything starts there, where no log is kept.
    let first = saved::save_first(control, &link, Some(provider), args)?;
    if let Some(fields) = forwarded.as_object_mut() {
        fields.remove("save_first");
        if let Some(first) = &first {
            fields.remove(saved_words(args));
            fields.insert("chat".into(), json!(first.chat));
            fields.insert("defer_prompt".into(), json!(true));
        }
    }
    // Its first message waits for this launch, and ends with one that failed.
    let sends = first.as_ref().filter(|first| first.sends);
    let began = sends.map(|first| control.launching_in_sandbox(&first.chat));
    if args["chat"].is_string() && !control.goes_on_with_a_chat()? {
        // It may be in use there: the sandbox makes one.
        forwarded
            .as_object_mut()
            .map(|fields| fields.remove("chat"));
    }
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
            &[chosen],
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
    let receipt = link.call(
        "create_agent",
        forwarded.clone(),
        timeout("create_agent", &forwarded),
    );
    if let Some(began) = began.filter(|_| may_run(&receipt)) {
        began();
    }
    let mut receipt = receipt.map_err(|error| older(&link, error))?;
    wrap(&name, &mut receipt);
    if let (Some(joining), Some(key)) = (&joining, receipt["process_key"].as_str()) {
        joining.keyed(key);
    }
    if chats {
        receipt["project"] = json!(vendetta_protocol::CHATS);
    }
    if let Some(first) = &first {
        receipt["saved"] = json!(true);
        if receipt["conversation_key"].is_null() {
            receipt["conversation_key"] = json!(first.conversation);
        }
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
    if let Some(first) = first.filter(|first| first.sends) {
        control.first_went_in_sandbox(&first.chat, args["manager"] == true, &mut receipt);
    }
    Ok(Some(receipt))
}

/// The words of a create that its saved first message has: any others are its sandbox's to refuse.
fn saved_words(args: &Value) -> &'static str {
    match args["manager"] == true {
        true => "task",
        false => "prompt",
    }
}

/// Whether a create's agent runs there, or may: then its first message waits for it, also when the
/// link was cut before the sandbox answered.
fn may_run(receipt: &Result<Value>) -> bool {
    match receipt {
        Ok(receipt) => receipt["process_key"].is_string(),
        Err(error) => vendetta_base::link::settled::cut_off(error),
    }
}

/// A refusal of a create's `chat` by a sandbox too old to know it, in words.
fn older(link: &Link, error: anyhow::Error) -> anyhow::Error {
    match launch::refuses_chat(&format!("{error:#}")) {
        true => anyhow::anyhow!(launch::runs_older(&format!(
            "sandbox {}",
            link.sandbox.name
        ))),
        false => error,
    }
}

/// Refuses a create's check that names a `chat` where the sandbox, running, is too old to
/// know it. A stopped one says so only once the create started it.
pub(crate) fn takes_chat(link: &Link, args: &Value) -> Result<()> {
    if !args["chat"].is_string()
        || link.known().state != Some(vendetta_protocol::SandboxState::Running)
    {
        return Ok(());
    }
    let check = json!({"project": link.sandbox.name, "cwd": link.sandbox.clone,
        "provider": args["provider"], "chat": args["chat"], "check_only": true});
    // Whatever else it says of this is its create's to say.
    match link.call("create_agent", check, Duration::from_secs(10)) {
        Err(error) if launch::refuses_chat(&format!("{error:#}")) => Err(older(link, error)),
        _ => Ok(()),
    }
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

/// The last process sandbox `link`'s history has for `conversation`, one of
/// its own keys, and whether it exited.
fn last_run(link: &Link, conversation: &str) -> Option<(String, bool)> {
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
    let before = last_run(&link, &target.key).map(|(process, _)| process);
    let mut receipt = forward(links, target, "resume_agent", args.clone())?;
    let name = target.sandbox.clone();
    // The resumed process, once the sandbox lists it. One that ended before a
    // listing saw it is in none: the history has it as exited.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut process = None;
    while process.is_none() && std::time::Instant::now() < deadline {
        if let Ok(listing) = link.call("list_agents", json!({}), Duration::from_secs(30)) {
            process = listing["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|agent| text(agent, "conversation_key") == target.key)
                .map(|agent| text(agent, "process_key").to_owned());
        }
        let last = (process.is_none() && before.is_some())
            .then(|| last_run(&link, &target.key))
            .flatten();
        ensure!(
            !last.is_some_and(|(last, exited)| exited && before != Some(last)),
            "It ended right after it was resumed, so nothing runs in this conversation now"
        );
        if process.is_none() {
            std::thread::sleep(Duration::from_millis(250));
        }
    }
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
/// Has the sandbox, which hears the host's owner ask whoever asked here, refuse
/// what is kept there to one who does not speak for them.
pub(super) fn unless_kept(control: &dyn Handle, args: &mut Value) {
    if !control.decides_for_owner() {
        args["unless_kept"] = json!(true);
    }
}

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
    let mut asked = args.clone();
    unless_kept(control, &mut asked);
    let mut inner =
        forward_raw(links, &target, "plan_history_deletion", asked).map_err(super::teams::stays)?;
    let inner_plan = inner["plan"].take();
    wrap(&target.sandbox, &mut inner);
    inner["plan"] = inner_plan;
    let entry = sandbox_entry(&target.sandbox, &inner["plan"]["entries"][0][0])?;
    ensure!(
        sandbox_key(&target.sandbox, &target.key).as_deref()
            == Some(&*vendetta_agents::agents::lifecycle::conversation(&entry)),
        "The sandbox planned another conversation's deletion"
    );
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
    let mut host: vendetta_agents::agents::deletion::Deletion =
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
    let conversation = vendetta_agents::agents::lifecycle::conversation(&entry);
    let _turn = vendetta_agents::agents::deletion::Deleting::begin(&conversation)?;
    // Read before what is bound, as a plugin deletes chats in between.
    let going = vendetta_agents::agents::lifecycle::on_their_way(Some(&conversation))?;
    // The host's part must still be what the owner confirmed before the
    // sandbox deletes anything, but for chats another Delete took.
    let fresh = vendetta_agents::agents::deletion::exited(&control.server_key()?, entry)?;
    let chats = &fresh.entries[0].1;
    host.entries[0].1.retain(|chat| chats.contains(chat));
    let taken = !chats.is_empty() && chats.iter().all(|chat| going.contains(chat));
    ensure!(
        serde_json::to_value(&fresh)? == serde_json::to_value(&host)?,
        "This conversation or its chats changed; review the deletion again"
    );
    let result = link(links, name)?.call(
        "delete_history",
        serde_json::to_value(DeleteHistory {
            plan: args.plan["inner"].clone(),
            unless_kept: args.unless_kept || !control.decides_for_owner(),
        })?,
        Duration::from_secs(60),
    );
    let result = result.map_err(super::teams::stays)?;
    let deleted: HistoryDeleted = serde_json::from_value(result)?;
    if !taken {
        control.carry_out_deletion(&fresh)?;
    }
    // Its history shows the deletion at once, not at the next refresh.
    if let Ok(sandbox) = link(links, name) {
        sandbox.refresh_now(links);
    }
    Ok(Some(serde_json::to_value(deleted)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_message_waits_for_an_agent_whose_launch_nobody_answered() {
        let lost = vendetta_protocol_rt::Uncertain("the link ended".into());
        assert!(may_run(&Err(lost.into())));
        assert!(may_run(&Err(anyhow::anyhow!(
            "worker_uncertain: m did not answer"
        ))));
        assert!(may_run(&Ok(json!({"process_key": "p"}))));
        assert!(!may_run(&Ok(json!({"rejected": true}))));
        assert!(!may_run(&Err(anyhow::anyhow!("no such login"))));
    }

    #[test]
    fn only_the_words_that_are_saved_stay_out_of_a_create() {
        assert_eq!(
            saved_words(&json!({"manager": true, "prompt": "p", "task": "t"})),
            "task"
        );
        assert_eq!(saved_words(&json!({"prompt": "p"})), "prompt");
    }
}
