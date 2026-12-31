//! Listing, reading, naming, waiting on, and closing agents; history listings; project items.

use super::*;
use vendetta_base::logins::Login;
use vendetta_protocol::rpc::agents::{
    AgentInWindow, AgentText, BindSessionProfile, CloseAgent, CloseIdleAgent, Conversation,
    ConversationCommands, ConversationInfo, ConversationUnsaved, Gone, HistoryListing,
    IdleAgentStatus, InputCheck, KillAgent, KnownProject, LaunchChoices, LaunchOptions,
    ListHistory, ListTmuxSessions, ProcessGone, ProcessReplaced, ProfileBound, ProjectItem,
    ReadAgent, RenameAgent, Renamed, Replaced, Screen, TmuxSessions, Unsaved, WaitForAgent, Waited,
};
use vendetta_protocol::rpc::control::{AdoptDeclared, Done, ProjectFiles, SetDeclared};
use vendetta_protocol::rpc::harnesses::{HarnessList, HarnessLogo, ListHarnesses, UnfoundProgram};
use vendetta_protocol::{Harnesses, LoginProvider, ProviderId};

pub(super) const METHODS: &[Method] = &[
    ("process_replaced", process_replaced),
    ("process_gone", process_gone),
    ("conversation_unsaved", conversation_unsaved),
    ("screen", screen),
    ("launch_options", launch_options),
    ("harnesses", harnesses),
    ("harness_logo", harness_logo),
    ("list_tmux_sessions", list_tmux_sessions),
    ("list_agents", list_agents),
    ("agent_in_window", agent_in_window),
    ("read_agent", read_agent),
    ("rename_agent", rename_agent),
    ("agent_info", agent_info),
    ("agent_commands", agent_commands),
    ("idle_agent_status", idle_agent_status),
    ("close_idle_agent", close_idle_agent),
    ("close_agent", close_agent),
    ("kill_agent", kill_agent),
    ("bind_session_profile", bind_session_profile),
    ("project_files", project_files),
    ("trust_project", project_item),
    ("start_declared", project_item),
    ("approve_project_item", project_item),
    ("set_declared", set_declared),
    ("adopt_declared", adopt_declared),
    ("wait_for_agent", wait_for_agent),
    ("list_history", list_history),
];

fn process_replaced(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ProcessReplaced = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(Replaced {
        replaced: replaced_process_exited(&args.previous, &args.current),
    })?)
}

/// Whether an exact process is proven gone, for a chat whose agent
/// and history are: never inferred from its absence from listings.
fn process_gone(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ProcessGone = serde_json::from_value(arguments)?;
    let (gone, project_removed) = super::process_gone(&args.process_key)?;
    Ok(serde_json::to_value(Gone {
        gone,
        project_removed,
        ended: vendetta_agents::agents::stopping::ended(&args.process_key),
        conversation_key: gone
            .then(|| vendetta_agents::agents::early_keys::conversation_of(&args.process_key))
            .flatten(),
    })?)
}

/// Whether a conversation was never saved, for a chat of one its agent left.
fn conversation_unsaved(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ConversationUnsaved = serde_json::from_value(arguments)?;
    let unsaved = vendetta_protocol::conversation_identity(&args.conversation_key)
        .zip(vendetta_protocol::process_identity(&args.process_key))
        .is_some_and(|((provider, session), (boot, harness, pid, start))| {
            // This exact process, alive throughout: its folders are read.
            let running = || vendetta_protocol_rt::process::process_start(pid) == start;
            provider == harness
                && boot == vendetta_ui_common::process::boot_id()
                && running()
                && history::never_saved(provider, session, pid)
                && running()
        });
    Ok(serde_json::to_value(Unsaved { unsaved })?)
}

/// Untrusted terminal output, for clients that draw it themselves.
fn screen(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_owner(name)?;
    let args: Screen = serde_json::from_value(arguments)?;
    let (pane, _) = control.resolve_recent(&args.id)?;
    let pane = pane.context(InputBlockReason::NoTerminal)?;
    let screen = control.terminals.screen(&pane)?;
    control.still(&args.id)?;
    let mut shown = vendetta_agents::terminals::screen::runs(&screen);
    shown.id = args.id;
    Ok(serde_json::to_value(shown)?)
}

/// What creating an agent offers: providers, models, and efforts.
fn launch_options(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: LaunchOptions = serde_json::from_value(arguments)?;
    let mut options = LaunchChoices {
        master_start: vendetta_agents::agents::master_start::startable(),
        window: vendetta_agents::agents::terminal::configured(),
        terminal: vendetta_agents::agents::terminal::default_terminal().to_owned(),
        ..vendetta_agents::agents::harnesses::options()?
    };
    // What rules deny on this worker's own places: its host and sandboxes.
    let mut places = vec![vendetta_protocol::rpc::projects::HOST.to_owned()];
    places.extend(
        vendetta_people::people::sandboxes::project_file::places()
            .into_iter()
            .map(|place| place.name),
    );
    placement(&mut options, &places);
    Ok(serde_json::to_value(options)?)
}

/// Sets `options`' `placement` for `places`: what rules deny, and each
/// harness with no usable login in one of this worker's sandboxes, saying
/// why, so a picker never offers it as the default (#528).
pub(crate) fn placement(options: &mut LaunchChoices, places: &[String]) {
    placed(
        options,
        places,
        vendetta_people::people::sandboxes::logins_missing,
    );
}

/// [`placement`], with `missing` saying which `(place, provider)` pairs have
/// no login there.
pub(super) fn placed(
    options: &mut LaunchChoices,
    places: &[String],
    missing: impl FnOnce(&[String], &[&str]) -> Vec<(String, String, String)>,
) {
    let providers: Vec<&str> = options
        .providers
        .iter()
        .map(|listed| listed.provider.as_str())
        .collect();
    options.placement = vendetta_projects::rules::options(
        places.iter().map(String::as_str),
        providers.iter().copied(),
    );
    for (place, provider, reason) in missing(places, &providers) {
        let verdict = options
            .placement
            .entry(place)
            .or_default()
            .entry(provider)
            .or_default();
        verdict.reason.get_or_insert(reason);
    }
}

/// Every harness, as clients show it: this worker's own, which the fleet's are joined to
/// (`fleet::route`).
fn harnesses(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: ListHarnesses = serde_json::from_value(arguments)?;
    // A config that does not load now takes nothing from the list.
    let (enabled, runs) = vendetta_base::config::load_current()
        .map(|config| {
            (
                vendetta_plugins::harness_plugin_names(&config.plugins),
                vendetta_plugins::harness_plugins(&config.plugins),
            )
        })
        .unwrap_or_default();
    let harnesses = Harnesses::new(vendetta_agents::agents::declared::list());
    let (mut unfound, mut undeclared) = (Vec::new(), Vec::new());
    for plugin in &enabled {
        let Some(Ok(id)) = plugin.strip_prefix("harness-").map(ProviderId::new) else {
            continue;
        };
        if let Some(program) = vendetta_agents::agents::harnesses::unfound(id.as_str()) {
            unfound.push(UnfoundProgram { id, program });
        } else if runs.contains(plugin) && harnesses.get(id.as_str()).is_none() {
            undeclared.push(id);
        }
    }
    Ok(serde_json::to_value(HarnessList {
        harnesses,
        unfound,
        undeclared,
        partial: false,
    })?)
}

/// One variant of a harness's logo, base64.
fn harness_logo(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let args: HarnessLogo = serde_json::from_value(arguments)?;
    let data = vendetta_agents::agents::declared::logo(args.id.as_str(), &args.hash, args.format)?;
    Ok(json!({"data": STANDARD.encode(&data)}))
}

/// The open terminal sessions a new agent can start in, and `projects`: the
/// other projects whose folder the worker knows, which a launch opens a
/// session for.
fn list_tmux_sessions(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: ListTmuxSessions = serde_json::from_value(arguments)?;
    let (sessions, history_projects) = control.discover_sessions_and_history()?;
    let open: Vec<(String, String)> = sessions
        .iter()
        .map(|session| (session.tmux_session_name.clone(), session.cwd.clone()))
        .collect();
    let projects = control.known_projects(&open, history_projects);
    let sessions = sessions.into_iter().map(TmuxSession::shown).collect();
    Ok(serde_json::to_value(TmuxSessions { sessions, projects })?)
}

/// The projects to offer beside the open sessions: those `found` (newest
/// first), then those the worker kept, once each by name, never one of
/// `open`'s, and only while their folder is there.
pub(super) fn offered(
    open: &[(String, String)],
    found: &[(String, String)],
    kept: &[(String, String)],
    exists: impl Fn(&str) -> bool,
) -> Vec<KnownProject> {
    let mut named: std::collections::HashSet<&str> =
        open.iter().map(|(name, _)| name.as_str()).collect();
    let mut projects = Vec::new();
    for (name, folder) in found.iter().chain(kept) {
        if name.is_empty() || named.contains(name.as_str()) || !exists(folder) {
            continue;
        }
        named.insert(name);
        projects.push(KnownProject {
            name: name.clone(),
            cwd: folder.clone(),
        });
    }
    projects
}

/// The one agent a desktop window shows, through whichever host's viewport is
/// in it; see [`AgentInWindow`].
fn agent_in_window(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    let args: AgentInWindow = serde_json::from_value(arguments)?;
    let listed = list_agents(control, name, json!({}))?;
    let agents = listed["agents"].as_array().cloned().unwrap_or_default();
    let terminals = control.terminals();
    let shown = |viewport: &str| terminals.innermost(viewport).map(|shown| shown.pane);
    let direct: Vec<&Value> = agents
        .iter()
        .filter(|agent| agent["pane"].as_str().is_some_and(str::is_empty))
        .filter(|agent| {
            agent["pid"]
                .as_u64()
                .and_then(|pid| u32::try_from(pid).ok())
                .is_some_and(|pid| vendetta_ui_common::desktop::descendant(pid, args.pid))
        })
        .collect();
    let in_window = terminals.viewport_in(args.pid);
    let (candidates, inside): (Vec<&Value>, bool) = match (in_window, direct.is_empty()) {
        (Some(viewport), true) => {
            let pane = shown(&viewport);
            (in_pane(&agents, pane.as_deref()), true)
        }
        // A terminal and an agent outside it could each be the one in focus.
        (Some(_), false) => (Vec::new(), true),
        (None, false) => (direct, true),
        (None, true) => {
            let last = terminals.viewports().into_iter().next();
            let pane = last.and_then(|viewport| shown(&viewport.id));
            (in_pane(&agents, pane.as_deref()), false)
        }
    };
    let agent = match candidates[..] {
        [agent] => agent.clone(),
        _ => Value::Null,
    };
    Ok(json!({"agent": agent, "in_window": inside}))
}

/// Sets `master` on the entry of the Master, or its past conversations; and
/// `master_moved` on one left running in the Master's folder after the
/// coordinator chose another worker to run the Master (`moved`).
pub(crate) fn mark_master(entries: &mut [Value], master: Option<&str>, moved: Option<&str>) {
    for entry in entries {
        let (project, cwd) = (
            entry["project"].as_str().unwrap_or_default().to_owned(),
            entry["cwd"].as_str().unwrap_or_default().to_owned(),
        );
        if vendetta_agents::agents::master_start::is_master(master, &project, &cwd) {
            entry["master"] = json!(true);
        } else if vendetta_agents::agents::master_start::is_master(moved, &project, &cwd) {
            entry["master_moved"] = json!(true);
        }
    }
}

fn in_pane<'a>(agents: &'a [Value], pane: Option<&str>) -> Vec<&'a Value> {
    let Some(pane) = pane.filter(|pane| !pane.is_empty()) else {
        return Vec::new();
    };
    agents
        .iter()
        .filter(|agent| agent["pane"].as_str() == Some(pane))
        .collect()
}

fn list_agents(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    // `local`: this worker's own, the fleet left out (`worker/fleet.rs`).
    let mut arguments = arguments;
    if let Some(object) = arguments.as_object_mut()
        && object.get("local").is_some_and(Value::is_boolean)
    {
        object.remove("local");
    }
    empty(&arguments)?;
    // Asked before it looks: one that became whole meanwhile is asked for again.
    let partial = crate::control::server::listing_partial();
    let listing = |agents: Vec<Value>| match partial {
        true => json!({"agents": agents, "partial": true}),
        false => json!({"agents": agents}),
    };
    let (_, panes) = control.snapshot()?;
    let master = control.master_project();
    let moved = vendetta_agents::agents::master_start::moved(control.terminals.socket())
        .ok()
        .flatten();
    type CachedAgents = (
        u64,
        u64,
        u64,
        Option<String>,
        Option<&'static str>,
        std::sync::Arc<vendetta_agents::agents::teams::Teams>,
        std::sync::Arc<vendetta_agents::agents::mutes::Mutes>,
        std::sync::Arc<vendetta_agents::agents::kept::Kept>,
        std::time::Instant,
        Vec<Identity>,
        Vec<Value>,
    );
    vendetta_instance::instance_local! {
        static LAST_AGENTS: std::sync::Mutex<Option<CachedAgents>> =
            std::sync::Mutex::new(None);
    }
    let scan_id = control.recent_scan_id();
    let pub_gen = crate::control::server::listing_published();
    let state_gen = state_generation();
    let teams_now = vendetta_agents::agents::teams::current();
    let mutes_now = vendetta_agents::agents::mutes::current();
    let kept_now = vendetta_agents::agents::kept::current();
    let cached = (scan_id != 0)
        .then(|| {
            LAST_AGENTS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_ref()
                .filter(|(id, p, sg, m, mv, t, mu, k, at, _, _)| {
                    *id == scan_id
                        && *p == pub_gen
                        && *sg == state_gen
                        && m.as_deref() == master
                        && *mv == moved
                        && std::sync::Arc::ptr_eq(t, &teams_now)
                        && std::sync::Arc::ptr_eq(mu, &mutes_now)
                        && std::sync::Arc::ptr_eq(k, &kept_now)
                        && at.elapsed() < recent_read()
                })
                .map(|(_, _, _, _, _, _, _, _, _, identities, values)| {
                    (identities.clone(), values.clone())
                })
        })
        .flatten();
    if let Some((identities, mut values)) = cached {
        control.unplaced = Default::default();
        for (identity, value) in identities.into_iter().zip(&mut values) {
            let id = control.handle(identity);
            if let Some(obj) = value.as_object_mut() {
                obj.insert("id".into(), Value::String(id));
            }
        }
        return Ok(listing(values));
    }
    let pid_info = control.recent_pid_info();
    let mut agents = Vec::new();
    let mut identities = Vec::new();
    let mut seen = std::collections::HashSet::new();
    // A linked window shows one pane in several sessions.
    let mut placements = std::collections::HashMap::<_, Vec<Value>>::new();
    for pane in panes.iter().filter(|pane| !pane.dead) {
        for agent in &pane.agents {
            placements
                .entry((pane.server.as_str(), pane.id.as_str(), agent.pid))
                .or_default()
                .push(json!({"tmux_session_id":pane.session,
                        "project":pane.project(),"window_index":pane.window_index,
                        "window_name":pane.window_name}));
        }
    }
    for pane in panes.iter() {
        if pane.dead {
            continue;
        }
        for agent in &pane.agents {
            if !seen.insert((pane.server.clone(), pane.id.clone(), agent.pid)) {
                continue;
            }
            let identity = Control::identity_with(Some(pane), agent, pid_info.as_deref());
            if identity.start.is_empty() || identity.pane_start.is_empty() {
                continue;
            }
            let id = control.handle(identity.clone());
            let mut described =
                serde_json::to_value(Control::describe(&id, Some(pane), agent, &identity))?;
            let mut sessions = placements
                .remove(&(pane.server.as_str(), pane.id.as_str(), agent.pid))
                .unwrap_or_default();
            sessions.sort_by_key(|placement| {
                placement["tmux_session_id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            });
            described["sessions"] = Value::Array(sessions);
            identities.push(identity);
            agents.push(described);
        }
    }
    let unplaced = std::mem::take(&mut control.unplaced);
    for found in unplaced.iter() {
        let identity = Control::identity_with(None, &found.agent, pid_info.as_deref());
        if identity.start.is_empty() {
            continue;
        }
        let id = control.handle(identity.clone());
        let mut described =
            serde_json::to_value(Control::describe(&id, None, &found.agent, &identity))?;
        described["sessions"] = json!([]);
        identities.push(identity);
        agents.push(described);
    }
    mark_master(&mut agents, master, moved);
    place_in_teams(&mut agents);
    let sighted = agents.iter().filter_map(|agent| {
        let session = agent["session_id"].as_str().unwrap_or_default();
        Some((agent["process_key"].as_str()?, session))
    });
    history::sight(sighted, &panes, &unplaced);
    mark_created(&mut agents, live_created);
    let busy = vendetta_agents::agents::teams::busy(&agents);
    vendetta_agents::agents::teams::mark_team_working(
        &vendetta_agents::agents::teams::current(),
        &mut agents,
        &busy,
    );
    vendetta_agents::agents::auto_delete::mark(&mut agents, control.master_project());
    vendetta_agents::agents::bindings::mark(&mut agents);
    vendetta_agents::agents::early_keys::mark(&mut agents);
    vendetta_agents::agents::homes::arrange(&mut agents, true);
    let now_ms = chrono::Utc::now().timestamp_millis();
    vendetta_agents::agents::relay::observe_quiet(&mut agents, now_ms);
    vendetta_agents::agents::message_log::turns::mark_quiet(&mut agents);
    vendetta_agents::agents::idle_members::observe(&mut agents, now_ms);
    vendetta_agents::agents::annotations::mark(&mut agents);
    vendetta_agents::agents::waiting_deletions::mark(&mut agents);
    vendetta_agents::agents::message_log::mark(&mut agents);
    if scan_id != 0
        && pub_gen == crate::control::server::published()
        && state_gen == state_generation()
    {
        *LAST_AGENTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((
            scan_id,
            pub_gen,
            state_gen,
            master.map(str::to_owned),
            moved,
            teams_now,
            mutes_now,
            kept_now,
            std::time::Instant::now(),
            identities,
            agents.clone(),
        ));
    }
    Ok(listing(agents))
}

fn read_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReadAgent = serde_json::from_value(arguments)?;
    let lines = args.lines.unwrap_or(200);
    ensure!(
        (1..=2000).contains(&lines),
        "lines must be between 1 and 2000"
    );
    let (pane, _) = control.resolve_recent(&args.id)?;
    let input = args.check_input.then(|| {
        let reason = control.prompt_preflight(&args.id, true, false).err();
        InputCheck {
            input_ready: reason.is_none(),
            input_blocked_reason: reason,
        }
    });
    let (text, unread) = match (&pane, &input) {
        (Some(pane), None) => (control.terminals.capture(pane, lines)?, false),
        // A readiness check answers without the text: an agent whose terminal
        // cannot be read, or in none, may still take input natively. Just
        // found unreadable, it is not waited for twice.
        (Some(_), Some(check))
            if check.input_blocked_reason == Some(InputBlockReason::ScreenUnread) =>
        {
            (String::new(), true)
        }
        (Some(pane), Some(_)) => match control.terminals.capture(pane, lines) {
            Ok(text) => (text, false),
            Err(_) => (String::new(), true),
        },
        (None, Some(_)) => (String::new(), false),
        (None, None) => bail!(InputBlockReason::NoTerminal),
    };
    if pane.is_some() {
        control.still(&args.id)?;
    }
    // Limit both history lines and unusually wide terminal output.
    let mut text = text.lines().rev().take(lines as usize).collect::<Vec<_>>();
    text.reverse();
    let text = text.join("\n");
    let mut start = text.len().saturating_sub(256 * 1024);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    Ok(serde_json::to_value(AgentText {
        text: text[start..].to_owned(),
        unread,
        id: args.id,
        truncated: start > 0,
        untrusted: true,
        input,
    })?)
}

fn rename_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: RenameAgent = serde_json::from_value(arguments)?;
    let conversation = match (args.id, args.conversation_key) {
        (Some(id), None) => control.message_target(&id)?.2,
        (None, Some(key)) => {
            ensure!(control.known_conversation(&key)?, "Unknown conversation");
            key
        }
        _ => bail!("Give either id or conversation_key"),
    };
    ensure!(
        !control.master_conversation(&conversation)?,
        "The Master is always called {MASTER}"
    );
    // Inside a sandbox its host's link names it as the file does.
    ensure!(
        control.sandbox_link || !vendetta_agents::agents::bindings::is_declared(&conversation, ""),
        "named_in_file: its project's vendetta.toml names it; rename it there"
    );
    let name = vendetta_agents::agents::names::set(&conversation, &args.name)?;
    // The owner named it: no prompt of theirs names it after this.
    if vendetta_agents::agents::teams::current().is_unnamed(&conversation) {
        let _ = vendetta_agents::agents::teams::update(|teams| {
            teams.set_unnamed(&conversation, false);
            Ok(())
        });
    }
    Ok(serde_json::to_value(Renamed {
        conversation_key: conversation,
        name,
    })?)
}

fn agent_info(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    // Its target, live handle, and the account's other sessions: reuse a recent
    // scan when fresh, or take one shared scan between them.
    control.one_scan(recent_read(), |control| {
        agent_info_now(control, name, arguments)
    })
}

fn agent_info_now(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Conversation = serde_json::from_value(arguments)?;
    let (provider, session_id, conversation, hint) = match (&args.id, args.conversation_key) {
        (Some(id), None) => control.message_target(id)?,
        (None, Some(key)) => {
            let (provider, session_id, hint) = control.conversation(&key)?;
            (provider, session_id, key, hint)
        }
        _ => bail!("Give either id or conversation_key"),
    };
    let (mut info, path) =
        vendetta_agents::agents::harness::info::read(&provider, &session_id, hint.as_deref())?;
    // A bridged session's account limits are as current as its live sessions'
    // newest reading, however the conversation is named.
    if vendetta_agents::agents::harness::of_conversation(&provider, &session_id).has_mod {
        match args
            .id
            .clone()
            .or_else(|| control.live_handle(&conversation))
        {
            Some(id) => control.live_usage(&id, &mut info),
            None => {
                let config = path.as_deref().and_then(|path| {
                    vendetta_agents::agents::harness_link::link(&provider)
                        .ok()?
                        .get()
                        .account(path)
                        .ok()
                        .flatten()
                });
                if let Some(config) = config {
                    let readings = control.account_readings(&config, None);
                    super::merge_live_limits(&provider, &mut info, None, readings);
                }
            }
        }
    }
    if let (Some(id), Some(path)) = (&args.id, path) {
        control.transcript_paths.insert(id.clone(), path);
    }
    // Where its live agent takes its logins, as it was started.
    let pid = match &args.id {
        Some(id) if control.agents.contains_key(id) => control
            .agents
            .get(id)
            .filter(|_| control.still(id).is_ok())
            .map(|identity| identity.pid),
        _ => control.live_pid(&conversation),
    };
    let taken = pid
        .map(|pid| vendetta_agents::agents::logins::of_process(&provider, pid))
        .unwrap_or_default();
    // On the coordinator's login its proxy hears the limits on every answer;
    // what is read here may be another account's.
    if vendetta_agents::agents::logins::claude_alone(&provider)
        && taken.logins.get(&LoginProvider::Claude) == Some(&Login::Coordinator)
    {
        info.limits =
            vendetta_people::claude_proxy::limits(vendetta_base::proxies::HOST, Login::Coordinator);
    }
    Ok(serde_json::to_value(ConversationInfo {
        info,
        id: args.id,
        conversation_key: conversation,
        logins: vendetta_agents::agents::logins::wire(&taken.logins),
        login: taken.pick(),
    })?)
}

fn agent_commands(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: Conversation = serde_json::from_value(arguments)?;
    let (conversation, recorded) = match (&args.id, args.conversation_key) {
        (Some(id), None) => (
            control.message_target(id)?.2,
            control.archives.get(id).map(|entry| (**entry).clone()),
        ),
        (None, Some(key)) => (key, None),
        _ => bail!("Give either id or conversation_key"),
    };
    let listed = control.commands(&conversation, recorded)?;
    Ok(serde_json::to_value(ConversationCommands {
        provider: listed.provider,
        live: listed.live,
        commands: listed.commands,
        id: args.id,
        conversation_key: conversation,
    })?)
}

fn idle_agent_status(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: IdleAgentStatus = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(control.idle_agent_status(&args.id))?)
}

fn close_idle_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: CloseIdleAgent = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(control.close_idle_agent(args)?)?)
}

fn close_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: CloseAgent = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(control.close_agent(
        &args.id,
        args.guard_state,
        None,
    )?)?)
}

fn kill_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: KillAgent = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(control.kill_agent(&args.id)?)?)
}

fn bind_session_profile(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: BindSessionProfile = serde_json::from_value(arguments)?;
    vendetta_agents::agents::session_profiles::validate(&args.session_profile)?;
    let (_, agent) = control.resolve(&args.id)?;
    ensure!(
        agent.provider == args.session_profile.provider.as_str() && !agent.session_id.is_empty(),
        "Binding requires an exact known conversation with the profile provider"
    );
    let identity = control
        .agents
        .get(&args.id)
        .context("Unknown exact agent handle")?;
    let token =
        vendetta_agents::agents::session_profiles::process_marker(agent.pid, &identity.start)
            .context("Agent was not launched with a capability profile")?;
    vendetta_agents::agents::session_profiles::verify_launch(
        &identity.server,
        &token,
        &args.expected_server_key,
        &args.expected_launch_token,
    )?;
    ensure!(
        discovery::process_start(agent.pid) == identity.start,
        "Agent process changed during profile binding"
    );
    vendetta_agents::agents::session_profiles::bind(
        agent.provider.as_str(),
        &agent.session_id,
        &token,
        Some(&args.session_profile),
    )?;
    Ok(serde_json::to_value(ProfileBound {
        id: args.id,
        bound: true,
    })?)
}

fn project_files(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let _: ProjectFiles = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(
        vendetta_projects::projects::file::listing(),
    )?)
}

/// Inside a sandbox, which of its agents its host's project file declares,
/// by this worker's own keys: its guards then keep them from its agents.
fn set_declared(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    ensure!(
        control.sandbox_link,
        "{name} is only for this sandbox's host"
    );
    let args: SetDeclared = serde_json::from_value(arguments)?;
    vendetta_agents::agents::bindings::set_sandbox_declared(args.keys)?;
    Ok(serde_json::to_value(Done {})?)
}

/// The owner binds a declared agent to one already running, by its handle,
/// conversation key, or process key: trusting the folder then starts none
/// beside it.
fn adopt_declared(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    control.owner_check().map_err(|why| {
        anyhow::anyhow!("owner_only: only the owner binds a declared agent to a running one: {why}")
    })?;
    let args: AdoptDeclared = serde_json::from_value(arguments)?;
    // Sandboxes' agents too: a nested call lists only this host's.
    let listing = control.call_local("list_agents", json!({}))?;
    let listed = listing["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|agent| {
            ["id", "conversation_key", "process_key"]
                .iter()
                .any(|field| agent[*field] == args.agent.as_str())
        })
        .cloned()
        .context("No running agent has that handle or key; see vendetta agent list")?;
    let adopted = vendetta_projects::projects::file::adopt(
        &args.folder,
        &args.id,
        &args.hash,
        control.master_project(),
        &listed,
    )?;
    Ok(serde_json::to_value(adopted)?)
}

fn project_item(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    // The owner as rules 1 and 2 say (`vendetta_agents::agents::owner`): no agent
    // runs the caller, and its terminal shows to a person, which a
    // detached tmux window, setsid, or a timer an agent starts does not.
    // An agent only as `[owner] agents_may` lets it trust or approve.
    if let Err(why) = control.owner_check()
        && !(matches!(name, "trust_project" | "approve_project_item") && control.delegated(name)?)
    {
        bail!(
            "owner_only: only the owner trusts a project, approves what its file adds, or starts its agents, from the chooser or the Vendetta app: {why}"
        );
    }
    let args: ProjectItem = serde_json::from_value(arguments)?;
    if name == "approve_project_item" {
        let (Some(kind), Some(id)) = (args.kind.as_deref(), args.id.as_deref()) else {
            bail!("approve_project_item takes {{folder, kind, id}}");
        };
        let shown = args
            .hash
            .as_deref()
            .context("approve_project_item takes the hash of the file you were shown")?;
        let approved = vendetta_projects::projects::file::approve(
            &args.folder,
            kind,
            id,
            shown,
            control.master_project(),
        )?;
        return Ok(serde_json::to_value(approved)?);
    }
    ensure!(args.kind.is_none(), "Only approve_project_item takes kind");
    match (name, args.trusted, args.id) {
        ("trust_project", Some(trusted), None) => Ok(serde_json::to_value(
            vendetta_projects::projects::file::set_trust(
                &args.folder,
                args.project_id.as_deref(),
                trusted,
                args.hash.as_deref(),
                control.master_project(),
            )?,
        )?),
        ("start_declared", None, Some(id)) => Ok(serde_json::to_value(
            vendetta_projects::projects::file::start(&args.folder, &id)?,
        )?),
        _ => bail!("trust_project takes {{folder, trusted}}; start_declared {{folder, id}}"),
    }
}

fn wait_for_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: WaitForAgent = serde_json::from_value(arguments)?;
    let seconds = args.timeout_seconds.unwrap_or(10);
    ensure!(seconds <= 30, "timeout_seconds must be between 0 and 30");
    let (_, initial) = control.resolve(&args.id)?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        // A stopping worker answers no wait: it would hold the stop.
        crate::control::server::ensure_serving()?;
        let (pane, agent) = match control.resolve(&args.id) {
            Ok(value) => value,
            Err(error) => {
                return Ok(serde_json::to_value(Waited {
                    id: Some(args.id),
                    unavailable: true,
                    detail: Some(error.to_string()),
                    agent: None,
                    changed: true,
                    timed_out: false,
                })?);
            }
        };
        let changed = agent.state != initial.state
            || agent.updated_ms != initial.updated_ms
            || agent.session_id != initial.session_id;
        let reached = args.state.map_or(changed, |state| agent.state == state);
        if reached || Instant::now() >= deadline {
            let identity = control
                .agents
                .get(&args.id)
                .context("Agent identity unavailable")?;
            return Ok(serde_json::to_value(Waited {
                agent: Some(Control::describe(&args.id, pane.as_ref(), &agent, identity)),
                changed,
                timed_out: !reached,
                ..Waited::default()
            })?);
        }
        thread::sleep(
            vendetta_protocol::scaled(Duration::from_millis(200))
                .min(deadline.saturating_duration_since(Instant::now())),
        );
    }
}

/// Each listed agent's place in a team: `manager` when it manages one, and
/// `managers`, its managers' conversations; and whether it is `muted`. A
/// process key in a team or muted follows its process to the conversation its
/// provider since named, and one whose process ended unnamed leaves.
fn place_in_teams(agents: &mut [Value]) {
    let named: Vec<(String, String)> = agents
        .iter()
        .filter_map(|agent| {
            let process = agent["process_key"].as_str()?;
            let conversation = agent["conversation_key"].as_str()?;
            (process != conversation).then(|| (process.to_owned(), conversation.to_owned()))
        })
        .collect();
    vendetta_agents::agents::joining::rename(&named);
    let keys: Vec<(&str, &str)> = agents
        .iter()
        .filter_map(|agent| {
            Some((
                agent["process_key"].as_str()?,
                agent["conversation_key"].as_str()?,
            ))
        })
        .collect();
    vendetta_agents::agents::early_keys::follow(&keys);
    vendetta_agents::agents::group_members::follow(agents);
    let teams = vendetta_agents::agents::teams::current();
    let stored = || {
        teams
            .managers
            .iter()
            .flat_map(|(manager, team)| std::iter::once(manager).chain(&team.members))
    };
    let renamed = named
        .iter()
        .any(|(process, _)| stored().any(|key| key == process));
    let ended = |key: &str| {
        vendetta_protocol::process_identity(key).is_some_and(|(boot, _, pid, start)| {
            boot != vendetta_ui_common::process::boot_id() || discovery::process_start(pid) != start
        })
    };
    let teams = if renamed || stored().any(|key| ended(key)) {
        let changed = vendetta_agents::agents::teams::update_now(|teams| {
            let before = teams.clone();
            teams.rename(&named);
            let renamed = teams.clone();
            teams.forget(ended);
            Ok((before, renamed, teams.clone()))
        });
        // Unlinked, nothing changed: it is made again at the next listing.
        if let Ok((before, renamed, after)) = changed {
            {
                use vendetta_agents::agents::shared::Shared;
                for (process, conversation) in &named {
                    if before.managers.contains_key(process)
                        || before
                            .managers
                            .values()
                            .any(|team| team.members.contains(process))
                    {
                        eprintln!(
                            "Teams: {process} is now {conversation}, as its provider named it"
                        );
                    }
                }
                for dropped in renamed.dropped(&after) {
                    eprintln!(
                        "Teams: {dropped}: its process ended before its provider named a conversation"
                    );
                }
            }
        }
        vendetta_agents::agents::teams::current()
    } else {
        teams
    };
    let mutes = vendetta_agents::agents::mutes::current();
    let mutes = if named.iter().any(|(process, _)| mutes.contains(process))
        || mutes.iter().any(|key| ended(key))
    {
        let changed = vendetta_agents::agents::mutes::update_now(|mutes| {
            vendetta_agents::agents::kept::rename(mutes, &named);
            let renamed = mutes.clone();
            vendetta_agents::agents::kept::forget(mutes, ended);
            Ok(renamed.difference(mutes).cloned().collect::<Vec<_>>())
        });
        if let Ok(forgotten) = changed {
            {
                for key in forgotten {
                    eprintln!(
                        "Mutes: unmuted {key}: its process ended before its provider named a conversation"
                    );
                }
            }
        }
        vendetta_agents::agents::mutes::current()
    } else {
        mutes
    };
    let order = vendetta_agents::agents::order::current();
    if named.iter().any(|(process, _)| order.contains(process))
        || order.iter().any(|key| ended(key))
    {
        let _ = vendetta_agents::agents::order::update_now(|order| {
            vendetta_agents::agents::order::rename(order, &named);
            vendetta_agents::agents::order::forget(order, ended);
            Ok(())
        });
    }
    if named
        .iter()
        .any(|(process, _)| vendetta_agents::agents::created::current().contains_key(process))
    {
        let _ = vendetta_agents::agents::created::update(|created| {
            Ok(vendetta_agents::agents::created::rename(created, &named))
        });
    }
    let pins = vendetta_agents::agents::pins::current();
    if named
        .iter()
        .any(|(process, _)| pins.agents.contains(process))
        || pins.agents.iter().any(|key| ended(key))
    {
        let _ = vendetta_agents::agents::pins::update_now(|pins| {
            pins.rename(&named);
            pins.forget(ended);
            Ok(())
        });
    }
    // A kept process key follows its conversation, but an ended one stays:
    // it still keeps that exited conversation.
    if named
        .iter()
        .any(|(process, _)| vendetta_agents::agents::kept::current().contains(process))
    {
        let _ = vendetta_agents::agents::kept::update(|kept| {
            Ok(vendetta_agents::agents::kept::rename(kept, &named))
        });
    }
    if named.iter().any(|(process, _)| {
        vendetta_agents::agents::kept::EPHEMERAL
            .current()
            .contains(process)
    }) {
        let _ = vendetta_agents::agents::kept::EPHEMERAL
            .update(|ephemeral| Ok(vendetta_agents::agents::kept::rename(ephemeral, &named)));
    }
    let kept = vendetta_agents::agents::kept::current();
    if !named.is_empty() {
        let _ = vendetta_agents::agents::names::rename(&named);
        vendetta_projects::workflows::assigned::rename(&named);
    }
    // A session grant follows its process to the conversation it names.
    vendetta_people::secrets::worker().renamed(&named);
    for agent in agents {
        place(&teams, &mutes, &kept, agent);
    }
}

/// When a live agent's conversation was created, as `list_history` reads it:
/// its transcript's creation first, as a resumed conversation's is long
/// before its process, else its process's start.
pub(super) fn live_created(agent: &Value) -> Option<i64> {
    let transcript = history::session_file_of(
        agent["provider"].as_str().unwrap_or_default(),
        agent["session_id"].as_str().unwrap_or_default(),
    );
    transcript
        .as_deref()
        .and_then(vendetta_agents::agents::created::transcript_created)
        .or_else(|| {
            let (boot, _, _, start) =
                vendetta_protocol::process_identity(agent["process_key"].as_str()?)?;
            (boot == vendetta_ui_common::process::boot_id())
                .then(|| vendetta_protocol_rt::process::started_ms(start))
                .flatten()
        })
}

/// Whether a message its owner sends to this conversation is saved, and starts it again once it
/// ended: right after a restart history has one that no listing does.
fn saves_messages(entry: &history::Entry) -> bool {
    !entry.session_id.is_empty()
        && vendetta_agents::agents::message_log::inbox::saves(
            vendetta_agents::agents::harness::of_entry(entry),
        )
}

/// Whether its sandbox's host may save them.
fn takes_given(entry: &history::Entry) -> bool {
    !entry.session_id.is_empty()
        && vendetta_agents::agents::message_log::inbox::host_saves(
            vendetta_agents::agents::harness::of_entry(entry),
        )
}

/// Each row's `created_ms`, by its conversation: the time kept for it, else
/// `first`, what this sight makes it, saved for the next. Unknown, absent.
pub(super) fn mark_created(rows: &mut [Value], first: impl Fn(&Value) -> Option<i64>) {
    let saved = vendetta_agents::agents::created::current();
    let seen: Vec<(String, Option<i64>)> = rows
        .iter()
        .filter_map(|row| {
            let key = row["conversation_key"].as_str()?;
            let kept = saved.contains_key(key);
            Some((key.to_owned(), if kept { None } else { first(row) }))
        })
        .collect();
    let created = vendetta_agents::agents::created::of(&seen);
    for row in rows {
        if let Some(at) = row["conversation_key"]
            .as_str()
            .and_then(|key| created.get(key))
        {
            row["created_ms"] = json!(at);
        }
    }
}

/// The live agents with something going on, by conversation, as
/// `list_agents` would mark their managers.
fn live_busy(
    panes: &[Pane],
    unplaced: &[Discovered],
    pid_info: Option<&HashMap<u32, (String, PathBuf)>>,
) -> HashMap<String, vendetta_agents::agents::teams::Busy> {
    let boot = vendetta_ui_common::process::boot_id();
    panes
        .iter()
        .filter(|pane| !pane.dead)
        .flat_map(|pane| &pane.agents)
        .chain(unplaced.iter().map(|found| &found.agent))
        .filter_map(|agent| {
            // Whether it only starts is told once its start is read.
            let busy = vendetta_agents::agents::teams::Busy::of(
                (&agent.title, agent.provider.as_str()),
                agent.state,
                agent.question_pending,
                &agent.detail,
                agent.updated_ms == 0,
            )?;
            let start = pid_info
                .and_then(|map| map.get(&agent.pid).map(|(start, _)| start.clone()))
                .unwrap_or_else(|| discovery::process_start(agent.pid));
            if start.is_empty() {
                return None;
            }
            let active = agent.question_pending
                || matches!(agent.state, State::Running | State::Approval)
                || agent.state == State::Input
                    && vendetta_protocol::history::asks(false, &agent.detail);
            if !active && !discovery::starting(agent.updated_ms, &start) {
                return None;
            }
            let key = conversation_key(
                boot,
                agent.provider.as_str(),
                agent.pid,
                &start,
                &agent.session_id,
            );
            Some((key, busy))
        })
        .collect()
}

fn list_history(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ListHistory = serde_json::from_value(arguments)?;
    let limit = args.limit.unwrap_or(256);
    ensure!((1..=2000).contains(&limit), "limit must be 1 to 2000");
    // Asked before it looks: one that became whole meanwhile is asked for again.
    let whole = crate::control::server::ensure_listed();
    let (_, panes) = control.snapshot()?;
    let names = vendetta_agents::agents::names::owner();
    let mut entries = Vec::new();
    let master = control.master_project();
    ensure!(
        args.conversation_key.is_none() || args.conversation_keys.is_empty(),
        "Name conversation_key or conversation_keys, not both"
    );
    ensure!(
        args.conversation_keys.len() <= 256,
        "conversation_keys names at most 256"
    );
    let keys: Vec<&str> = args
        .conversation_key
        .iter()
        .chain(&args.conversation_keys)
        .map(String::as_str)
        .collect();
    ensure!(
        keys.iter().all(|key| !key.is_empty() && key.len() <= 8192),
        "conversation_key must be 1 to 8192 bytes"
    );
    if keys.is_empty() {
        type CachedHistory = (
            u64,
            u64,
            u64,
            usize,
            Option<String>,
            std::sync::Arc<vendetta_agents::agents::teams::Teams>,
            std::sync::Arc<vendetta_agents::agents::mutes::Mutes>,
            std::sync::Arc<vendetta_agents::agents::kept::Kept>,
            std::time::Instant,
            std::sync::Arc<HashMap<String, std::sync::Arc<history::Entry>>>,
            Vec<Value>,
        );
        vendetta_instance::instance_local! {
            static LAST_HISTORY: std::sync::Mutex<Option<CachedHistory>> =
                std::sync::Mutex::new(None);
        }
        let scan_id = control.recent_scan_id();
        let pub_gen = crate::control::server::listing_published();
        let state_gen = state_generation();
        let teams_now = vendetta_agents::agents::teams::current();
        let mutes_now = vendetta_agents::agents::mutes::current();
        let kept_now = vendetta_agents::agents::kept::current();
        let cached = (scan_id != 0)
            .then(|| {
                LAST_HISTORY
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .as_ref()
                    .filter(|(id, p, sg, l, m, t, mu, k, at, _, _)| {
                        *id == scan_id
                            && *p == pub_gen
                            && *sg == state_gen
                            && *l == limit
                            && m.as_deref() == master
                            && std::sync::Arc::ptr_eq(t, &teams_now)
                            && std::sync::Arc::ptr_eq(mu, &mutes_now)
                            && std::sync::Arc::ptr_eq(k, &kept_now)
                            && at.elapsed() < std::time::Duration::from_secs(2)
                    })
                    .map(|(_, _, _, _, _, _, _, _, _, raw_entries, values)| {
                        (raw_entries.clone(), values.clone())
                    })
            })
            .flatten();
        if let Some((raw_entries, mut values)) = cached {
            for value in &mut values {
                let Some(old_id) = value["id"].as_str().map(str::to_owned) else {
                    continue;
                };
                let Some(entry) = raw_entries.get(&old_id) else {
                    continue;
                };
                let key = (entry.agent_key(), entry.session_id.clone());
                let id = if let Some(id) = control.archive_ids.get(&key) {
                    id.clone()
                } else {
                    control.next += 1;
                    let id = format!("history-{}-{}", control.namespace, control.next);
                    control.archive_ids.insert(key, id.clone());
                    id
                };
                let resumed = control.resumed.contains(&id);
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("id".into(), Value::String(id.clone()));
                    obj.insert("resumed".into(), Value::Bool(resumed));
                }
                control.archives.insert(id, entry.clone());
            }
            vendetta_agents::agents::homes::arrange(&mut values, false);
            return Ok(json!({ "entries": values }));
        }
        let listed = history::refresh(&panes, &control.unplaced, limit);
        let mut raw_entries = HashMap::with_capacity(listed.len());
        for mut entry in listed {
            let is_master = vendetta_agents::agents::master_start::is_master(
                master,
                &entry.project,
                &entry.cwd,
            );
            if is_master {
                entry.title = MASTER.into();
            }
            let key = (entry.agent_key(), entry.session_id.clone());
            let id = if let Some(id) = control.archive_ids.get(&key) {
                id.clone()
            } else {
                control.next += 1;
                let id = format!("history-{}-{}", control.namespace, control.next);
                control.archive_ids.insert(key, id.clone());
                id
            };
            let located = vendetta_projects::projects::registry::locate(&entry.cwd);
            let project_name = vendetta_projects::projects::registry::name_of(&located.id);
            let mut shown = entry.clone();
            if let Some(name) = &project_name
                && entry.server.is_empty()
                && located.id != vendetta_protocol::rpc::projects::CHATS_ID
                && vendetta_projects::projects::registry::gone(&entry.cwd)
            {
                shown.project = name.clone();
            }
            let conversation = conversation_key(
                &entry.boot,
                &entry.provider,
                entry.pid,
                &entry.process_start,
                &entry.session_id,
            );
            let listing = HistoryListing {
                entry: shown,
                id: id.clone(),
                project_id: located.id,
                project_name,
                checkout: located.checkout,
                branch: located.branch,
                exited: entry.exited,
                observed: history::observed(&entry),
                starting: !entry.exited
                    && discovery::starting(entry.updated_ms, &entry.process_start),
                resumed: control.resumed.contains(&id),
                saves_messages: saves_messages(&entry),
                saves_voice: saves_messages(&entry),
                takes_given: takes_given(&entry),
                named: names.contains_key(&conversation),
                conversation_key: conversation,
                process_key: process_key(
                    &entry.boot,
                    &entry.provider,
                    entry.pid,
                    &entry.process_start,
                ),
                early_keys: Vec::new(),
                process_key_spent: false,
                master: is_master,
                manager: false,
                managers: Vec::new(),
                team_updates: None,
                muted: false,
                kept: false,
                team_working: false,
                team_member: None,
                ephemeral: false,
                deletes_ms: None,
                deletion: None,
                created_ms: None,
                declared: None,
                annotations: Default::default(),
                closed: false,
                log_chat: None,
                picture: None,
                sandbox: None,
                worker: None,
                shared: None,
            };
            let value = serde_json::to_value(listing)?;
            // One copy, which every connection's handles share.
            let entry = std::sync::Arc::new(entry);
            control.archives.insert(id.clone(), entry.clone());
            raw_entries.insert(id, entry);
            entries.push(value);
        }
        mark_created(&mut entries, |entry| {
            vendetta_agents::agents::created::transcript_created(
                entry["session_file"].as_str().unwrap_or_default(),
            )
            .or_else(|| {
                (entry["boot"] == vendetta_ui_common::process::boot_id())
                    .then(|| {
                        vendetta_protocol_rt::process::started_ms(
                            entry["process_start"].as_str().unwrap_or_default(),
                        )
                    })
                    .flatten()
            })
        });
        let teams = vendetta_agents::agents::teams::current();
        let mutes = vendetta_agents::agents::mutes::current();
        let kept = vendetta_agents::agents::kept::current();
        for value in &mut entries {
            place(&teams, &mutes, &kept, value);
        }
        let pid_info = control.recent_pid_info();
        vendetta_agents::agents::teams::mark_team_working(
            &teams,
            &mut entries,
            &live_busy(&panes, &control.unplaced, pid_info.as_deref()),
        );
        vendetta_agents::agents::auto_delete::mark(&mut entries, master);
        vendetta_agents::agents::bindings::mark(&mut entries);
        vendetta_agents::agents::stopping::mark_closed(&mut entries);
        vendetta_agents::agents::early_keys::mark(&mut entries);
        vendetta_agents::agents::annotations::mark(&mut entries);
        vendetta_agents::agents::waiting_deletions::mark(&mut entries);
        vendetta_agents::agents::message_log::mark(&mut entries);
        let mut listing = json!({ "entries": entries });
        vendetta_people::people::remote::sort_history(&mut listing);
        if let Some(sorted) = listing["entries"].as_array()
            && sorted.len() == raw_entries.len()
            && scan_id != 0
            && pub_gen == crate::control::server::published()
            && state_gen == state_generation()
        {
            *LAST_HISTORY
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((
                scan_id,
                pub_gen,
                state_gen,
                limit,
                master.map(str::to_owned),
                teams_now,
                mutes_now,
                kept_now,
                std::time::Instant::now(),
                std::sync::Arc::new(raw_entries),
                sorted.clone(),
            ));
        }
        if let Some(entries) = listing["entries"].as_array_mut() {
            vendetta_agents::agents::homes::arrange(entries, false);
        }
        return Ok(listing);
    }
    let unread = history::unread();
    let listed = {
        let mut listed = history::refresh_conversations(&panes, &control.unplaced, &keys);
        listed.truncate(limit);
        listed
    };
    // It runs, and may be found yet: whoever asks for it by its key asks again.
    if let Err(starting) = whole {
        let found: std::collections::HashSet<_> = history::live_entries(&panes, &control.unplaced)
            .iter()
            .map(history::Entry::agent_key)
            .collect();
        let unlisted =
            |entry: &history::Entry| !entry.exited && !found.contains(&entry.agent_key());
        if listed.iter().any(unlisted) {
            return Err(starting);
        }
    }
    // Those a resume goes on with, though their process went on to another one.
    let went_on: Vec<String> = (listed.iter())
        .filter(|entry| entry.exited && history::went_on(entry))
        .map(history::Entry::conversation)
        .collect();
    for mut entry in listed {
        let is_master =
            vendetta_agents::agents::master_start::is_master(master, &entry.project, &entry.cwd);
        if is_master {
            entry.title = MASTER.into();
        }
        let key = (entry.agent_key(), entry.session_id.clone());
        let id = if let Some(id) = control.archive_ids.get(&key) {
            id.clone()
        } else {
            control.next += 1;
            let id = format!("history-{}-{}", control.namespace, control.next);
            control.archive_ids.insert(key, id.clone());
            id
        };
        let located = vendetta_projects::projects::registry::locate(&entry.cwd);
        let project_name = vendetta_projects::projects::registry::name_of(&located.id);
        let mut shown = entry.clone();
        // Its folder removed, one outside every terminal stays in its project.
        if let Some(name) = &project_name
            && entry.server.is_empty()
            && located.id != vendetta_protocol::rpc::projects::CHATS_ID
            && vendetta_projects::projects::registry::gone(&entry.cwd)
        {
            shown.project = name.clone();
        }
        let conversation = conversation_key(
            &entry.boot,
            &entry.provider,
            entry.pid,
            &entry.process_start,
            &entry.session_id,
        );
        let listing = HistoryListing {
            entry: shown,
            id: id.clone(),
            project_id: located.id,
            project_name,
            checkout: located.checkout,
            branch: located.branch,
            exited: entry.exited,
            observed: history::observed(&entry),
            starting: !entry.exited && discovery::starting(entry.updated_ms, &entry.process_start),
            resumed: control.resumed.contains(&id),
            saves_messages: saves_messages(&entry),
            saves_voice: saves_messages(&entry),
            takes_given: takes_given(&entry),
            // The title is a name the owner gave the conversation.
            named: names.contains_key(&conversation),
            conversation_key: conversation,
            process_key: process_key(
                &entry.boot,
                &entry.provider,
                entry.pid,
                &entry.process_start,
            ),
            early_keys: Vec::new(),
            process_key_spent: false,
            master: is_master,
            manager: false,
            managers: Vec::new(),
            team_updates: None,
            muted: false,
            kept: false,
            team_working: false,
            team_member: None,
            ephemeral: false,
            deletes_ms: None,
            deletion: None,
            created_ms: None,
            declared: None,
            annotations: Default::default(),
            closed: false,
            log_chat: None,
            picture: None,
            sandbox: None,
            worker: None,
            shared: None,
        };
        let value = serde_json::to_value(listing)?;
        control.archives.insert(id, std::sync::Arc::new(entry));
        entries.push(value);
    }
    mark_created(&mut entries, |entry| {
        vendetta_agents::agents::created::transcript_created(
            entry["session_file"].as_str().unwrap_or_default(),
        )
        .or_else(|| {
            (entry["boot"] == vendetta_ui_common::process::boot_id())
                .then(|| {
                    vendetta_protocol_rt::process::started_ms(
                        entry["process_start"].as_str().unwrap_or_default(),
                    )
                })
                .flatten()
        })
    });
    let teams = vendetta_agents::agents::teams::current();
    let mutes = vendetta_agents::agents::mutes::current();
    let kept = vendetta_agents::agents::kept::current();
    for value in &mut entries {
        place(&teams, &mutes, &kept, value);
    }
    let pid_info = control.recent_pid_info();
    vendetta_agents::agents::teams::mark_team_working(
        &teams,
        &mut entries,
        &live_busy(&panes, &control.unplaced, pid_info.as_deref()),
    );
    vendetta_agents::agents::auto_delete::mark(&mut entries, master);
    vendetta_agents::agents::bindings::mark(&mut entries);
    vendetta_agents::agents::stopping::mark_closed(&mut entries);
    vendetta_agents::agents::early_keys::mark(&mut entries);
    vendetta_agents::agents::homes::arrange(&mut entries, true);
    vendetta_agents::agents::annotations::mark(&mut entries);
    vendetta_agents::agents::waiting_deletions::mark(&mut entries);
    vendetta_agents::agents::message_log::mark(&mut entries);
    let mut listing = json!({ "entries": entries });
    // This worker's own, not among the entries.
    let left_out: Vec<&str> = keys
        .iter()
        .copied()
        .filter(|key| {
            vendetta_protocol::conversation_identity(key).is_some()
                || vendetta_protocol::process_identity(key).is_some()
        })
        .filter(|key| {
            listing["entries"]
                .as_array()
                .is_none_or(|entries| entries.iter().all(|e| e["conversation_key"] != *key))
        })
        .collect();
    let (mut recorded, mut deleted) = (went_on, Vec::new());
    if !left_out.is_empty() {
        deleted = history::deleted_for_good(&left_out).unwrap_or_else(|error| {
            eprintln!("Which conversations were deleted can't be told: {error:#}");
            Vec::new()
        });
        recorded.extend(history::recorded_of(&left_out));
    }
    for (field, keys) in [("recorded", recorded), ("deleted", deleted)] {
        if !keys.is_empty() {
            listing[field] = keys
                .into_iter()
                .map(|key| json!({"conversation_key": key}))
                .collect();
        }
    }
    if history::unread() != unread {
        listing["incomplete"] = json!(true);
    }
    vendetta_people::people::remote::sort_history(&mut listing);
    Ok(listing)
}

#[cfg(test)]
mod tests {
    use super::{offered, place_in_teams};
    use serde_json::json;

    /// Each connection lists from a scan of its own, and a slow one's may
    /// come after a newer one's, which saw the agent's conversation named.
    #[test]
    fn a_listing_older_than_an_agents_name_still_shows_its_team() {
        let _world = crate::world::World::new();
        let pid = std::process::id();
        let process = vendetta_protocol::process_key(
            vendetta_ui_common::process::boot_id(),
            "fixture",
            pid,
            &vendetta_agents::agents::discovery::process_start(pid),
        );
        vendetta_agents::agents::teams::update(|teams| {
            teams.assign("lead", std::slice::from_ref(&process))
        })
        .unwrap();
        vendetta_agents::agents::mutes::update(|mutes| {
            mutes.insert(process.clone());
            Ok(())
        })
        .unwrap();
        let named = json!({"process_key": process, "conversation_key": "named"});
        let unnamed = json!({"process_key": process, "conversation_key": process});
        let listed = |listed: &serde_json::Value, scan: &str| {
            let mut agents = [listed.clone()];
            place_in_teams(&mut agents);
            assert_eq!(agents[0]["managers"], json!(["lead"]), "{scan}");
            assert_eq!(agents[0]["muted"], true, "{scan}");
        };
        listed(&unnamed, "the first scan");
        // Named by a newer listing that has not saved its team's change yet.
        vendetta_agents::agents::joining::rename(&[(process.clone(), "named".to_owned())]);
        listed(&unnamed, "an older scan, the team not saved");
        listed(&named, "the newer scan");
        listed(&unnamed, "an older scan, the team saved");
    }

    fn pair(name: &str, folder: &str) -> (String, String) {
        (name.to_owned(), folder.to_owned())
    }

    /// A project whose last agent was deleted and whose session closed is still
    /// offered from the folder the worker kept; an open session is offered as
    /// itself, history and project files before what was kept, each once, and
    /// a folder that is gone not at all.
    #[test]
    fn projects_without_a_session_are_offered_from_their_known_folder() {
        let open = [pair("vendetta", "/p/vendetta")];
        let found = [
            pair("blog", "/p/blog"),
            pair("vendetta", "/p/vendetta/sub"),
            pair("blog", "/p/blog-old"),
        ];
        let kept = [
            pair("shkolo-calendar", "/p/shkolo-calendar"),
            pair("blog", "/p/blog"),
            pair("removed", "/p/removed"),
        ];
        let projects = offered(&open, &found, &kept, |folder| folder != "/p/removed");
        assert_eq!(
            serde_json::to_value(projects).unwrap(),
            json!([
                json!({"name": "blog", "cwd": "/p/blog"}),
                json!({"name": "shkolo-calendar", "cwd": "/p/shkolo-calendar"}),
            ])
        );
    }
}
