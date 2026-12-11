//! Listing, reading, naming, waiting on, and closing agents; history listings; project items.

use super::*;
use vendetta_protocol::rpc::agents::{
    AgentInWindow, AgentText, BindSessionProfile, CloseAgent, CloseIdleAgent, Conversation,
    ConversationCommands, ConversationInfo, Gone, HistoryList, HistoryListing, IdleAgentStatus,
    InputCheck, KillAgent, KnownProject, LaunchChoices, LaunchOptions, ListHistory,
    ListTmuxSessions, ProcessGone, ProcessReplaced, ProfileBound, ProjectItem, ReadAgent,
    RenameAgent, Renamed, Replaced, Screen, TmuxSessions, WaitForAgent, Waited,
};
use vendetta_protocol::rpc::control::{AdoptDeclared, Done, ProjectFiles, SetDeclared};
use vendetta_protocol::rpc::harnesses::HarnessLogo;

pub(super) const METHODS: &[Method] = &[
    ("process_replaced", process_replaced),
    ("process_gone", process_gone),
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
    })?)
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

/// Sets `options`' `placement` for `places`.
pub(crate) fn placement(options: &mut LaunchChoices, places: &[String]) {
    let providers: Vec<&str> = options
        .providers
        .iter()
        .map(|listed| listed.provider.as_str())
        .collect();
    options.placement = vendetta_projects::rules::options(
        places.iter().map(String::as_str),
        providers.iter().copied(),
    );
}

/// Every harness, as clients show it.
fn harnesses(_control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    empty(&arguments)?;
    Ok(json!({"harnesses": vendetta_agents::agents::declared::list()}))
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
    let sessions = control.discover_sessions()?;
    let open: Vec<(String, String)> = sessions
        .iter()
        .map(|session| (session.tmux_session_name.clone(), session.cwd.clone()))
        .collect();
    let projects = control.known_projects(&open);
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
    let (_, panes) = control.snapshot()?;
    let mut agents = Vec::new();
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
    for pane in &panes {
        if pane.dead {
            continue;
        }
        for agent in &pane.agents {
            if !seen.insert((pane.server.clone(), pane.id.clone(), agent.pid)) {
                continue;
            }
            let identity = Control::identity(Some(pane), agent);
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
            agents.push(described);
        }
    }
    for found in std::mem::take(&mut control.unplaced) {
        let identity = Control::identity(None, &found.agent);
        if identity.start.is_empty() {
            continue;
        }
        let id = control.handle(identity.clone());
        let mut described =
            serde_json::to_value(Control::describe(&id, None, &found.agent, &identity))?;
        described["sessions"] = json!([]);
        agents.push(described);
    }
    let moved = vendetta_agents::agents::master_start::moved(control.terminals.socket())
        .ok()
        .flatten();
    mark_master(&mut agents, control.master_project(), moved);
    place_in_teams(&mut agents);
    let working: std::collections::HashSet<String> = agents
        .iter()
        .filter(|agent| vendetta_agents::agents::teams::works(agent))
        .filter_map(|agent| agent["conversation_key"].as_str().map(str::to_owned))
        .collect();
    vendetta_agents::agents::teams::mark_team_working(
        &vendetta_agents::agents::teams::current(),
        &mut agents,
        &working,
    );
    vendetta_agents::agents::auto_delete::mark(&mut agents, control.master_project());
    vendetta_agents::agents::bindings::mark(&mut agents);
    let now_ms = chrono::Utc::now().timestamp_millis();
    vendetta_agents::agents::relay::observe_quiet(&mut agents, now_ms);
    vendetta_agents::agents::idle_members::observe(&mut agents, now_ms);
    vendetta_agents::agents::annotations::mark(&mut agents);
    Ok(json!({"agents":agents}))
}

fn read_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ReadAgent = serde_json::from_value(arguments)?;
    let lines = args.lines.unwrap_or(200);
    ensure!(
        (1..=2000).contains(&lines),
        "lines must be between 1 and 2000"
    );
    let (pane, _) = control.resolve_recent(&args.id)?;
    // An agent outside tmux has no terminal to read, but its
    // readiness is still known from its native state.
    let text = match pane {
        Some(pane) => {
            let text = control.terminals.capture(&pane, lines)?;
            control.still(&args.id)?;
            text
        }
        None if args.check_input => String::new(),
        None => bail!(InputBlockReason::NoTerminal),
    };
    // Limit both history lines and unusually wide terminal output.
    let mut text = text.lines().rev().take(lines as usize).collect::<Vec<_>>();
    text.reverse();
    let text = text.join("\n");
    let mut start = text.len().saturating_sub(256 * 1024);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let input = args.check_input.then(|| {
        let reason = control.prompt_preflight(&args.id, true, false).err();
        InputCheck {
            input_ready: reason.is_none(),
            input_blocked_reason: reason,
        }
    });
    Ok(serde_json::to_value(AgentText {
        text: text[start..].to_owned(),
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
    // Its target, live handle, and the account's other sessions: one scan
    // between them, not one each (the apps ask every few seconds).
    control.one_moment(|control| agent_info_now(control, name, arguments))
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
    if vendetta_agents::agents::harness::capabilities(&provider).has_mod {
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
    let taken = control
        .live_pid(&conversation)
        .map(|pid| vendetta_agents::agents::logins::of_process(&provider, pid))
        .unwrap_or_default();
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
            control.archives.get(id).cloned(),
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
    Ok(serde_json::to_value(
        control.close_agent(&args.id, args.guard_state)?,
    )?)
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
        && !(matches!(name, "trust_project" | "approve_project_item") && control.delegated(name))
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
    let expected = control
        .agents
        .get(&args.id)
        .context("Unknown agent handle; call list_agents first")?
        .clone();
    let (_, initial) = control.resolve(&args.id)?;
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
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
            return Ok(serde_json::to_value(Waited {
                agent: Some(Control::describe(
                    &args.id,
                    pane.as_ref(),
                    &agent,
                    &expected,
                )),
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
        let changed = vendetta_agents::agents::teams::update(|teams| {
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
        let changed = vendetta_agents::agents::mutes::update(|mutes| {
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

/// The conversations of live agents that work for their managers'
/// `team_working`, as `list_agents` would mark them.
fn live_working(panes: &[Pane], unplaced: &[Discovered]) -> std::collections::HashSet<String> {
    let boot = vendetta_ui_common::process::boot_id();
    panes
        .iter()
        .filter(|pane| !pane.dead)
        .flat_map(|pane| &pane.agents)
        .chain(unplaced.iter().map(|found| &found.agent))
        .filter_map(|agent| {
            let start = discovery::process_start(agent.pid);
            if start.is_empty() {
                return None;
            }
            let described = json!({
                "state": agent.state,
                "question_pending": agent.question_pending,
                "detail": agent.detail,
                "starting": discovery::starting(agent.updated_ms, &start),
            });
            vendetta_agents::agents::teams::works(&described).then(|| {
                conversation_key(
                    boot,
                    agent.provider.as_str(),
                    agent.pid,
                    &start,
                    &agent.session_id,
                )
            })
        })
        .collect()
}

fn list_history(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ListHistory = serde_json::from_value(arguments)?;
    let limit = args.limit.unwrap_or(256);
    ensure!((1..=2000).contains(&limit), "limit must be 1 to 2000");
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
    let listed = if keys.is_empty() {
        history::refresh(&panes, &control.unplaced, limit)
    } else {
        let mut listed = history::refresh_conversations(&panes, &control.unplaced, &keys);
        listed.truncate(limit);
        listed
    };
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
            starting: !entry.exited && discovery::starting(entry.updated_ms, &entry.process_start),
            resumed: control.resumed.contains(&id),
            // The title is a name the owner gave the conversation.
            named: names.contains_key(&conversation),
            conversation_key: conversation,
            process_key: process_key(
                &entry.boot,
                &entry.provider,
                entry.pid,
                &entry.process_start,
            ),
            master: is_master,
            manager: false,
            managers: Vec::new(),
            muted: false,
            kept: false,
            team_working: false,
            ephemeral: false,
            deletes_ms: None,
            declared: None,
            annotations: Default::default(),
            picture: None,
            sandbox: None,
            worker: None,
            shared: None,
        };
        let value = serde_json::to_value(listing)?;
        control.archives.insert(id, entry);
        entries.push(value);
    }
    let teams = vendetta_agents::agents::teams::current();
    let mutes = vendetta_agents::agents::mutes::current();
    let kept = vendetta_agents::agents::kept::current();
    for value in &mut entries {
        place(&teams, &mutes, &kept, value);
    }
    vendetta_agents::agents::teams::mark_team_working(
        &teams,
        &mut entries,
        &live_working(&panes, &control.unplaced),
    );
    vendetta_agents::agents::auto_delete::mark(&mut entries, master);
    vendetta_agents::agents::bindings::mark(&mut entries);
    vendetta_agents::agents::annotations::mark(&mut entries);
    // The marks are the shared listing's; the answer is read back as typed.
    let entries = entries
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<HistoryListing>, _>>()?;
    Ok(serde_json::to_value(HistoryList { entries })?)
}

#[cfg(test)]
mod tests {
    use super::offered;
    use serde_json::json;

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
