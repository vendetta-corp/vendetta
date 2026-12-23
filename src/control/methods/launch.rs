//! Creating and resuming agents, and starting the Master.

use super::*;
use vendetta_protocol::rpc::control::{
    ConfirmMasterStart, Confirmed, HarnessAnswer, HarnessCall, MasterFeed, Told,
    ToolsHarnessImport, ToolsHarnessImported,
};
use vendetta_protocol::rpc::groups::{Resume, Why};
use vendetta_protocol::rpc::launch::{
    Checked, CreateAgent, Created, DeliverFirst, InTerminal, Launched, Managed, Placement,
    ResumeAgent, Resumed,
};
use vendetta_protocol::rpc::people::{MasterStarted, StartMaster};

pub(super) const METHODS: &[Method] = &[
    ("start_master", start_master),
    ("master_feed", master_feed),
    ("confirm_master_start", confirm_master_start),
    ("create_agent", create_agent),
    ("resume_agent", resume_agent),
    ("deliver_first", deliver_first),
    ("harness_call", harness_call),
    ("tools_harness_import", tools_harness_import),
];

/// One call of a harness a plugin serves, for a process of yours that is not
/// the worker, such as the scheduler: only the worker reaches a plugin's
/// socket. A launch's call waits for a starting plugin as the worker's do.
fn harness_call(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    control.require_not_agent(name)?;
    let call: HarnessCall = serde_json::from_value(arguments)?;
    let harness = call.harness.as_str();
    let mut request: vendetta_harness::rpc::Request =
        serde_json::from_value(call.request).context("Invalid harness request")?;
    relayable(&request)?;
    // A headless answer runs the program this worker runs the harness through.
    if let vendetta_harness::rpc::Request::CompleteCommand(complete) = &mut request
        && vendetta_agents::agents::harnesses::configured(harness)
    {
        complete.program =
            vendetta_agents::agents::harnesses::program(harness, std::path::Path::new("/"))?;
    }
    if let vendetta_harness::rpc::Request::TalkCommand(talk) = &mut request
        && vendetta_agents::agents::harnesses::configured(harness)
    {
        talk.program =
            vendetta_agents::agents::harnesses::program(harness, std::path::Path::new("/"))?;
    }
    let link = vendetta_agents::agents::harness_link::held(harness)?;
    let answer = HarnessAnswer(vendetta_harness::rpc::answer(link.get(), request)?);
    Ok(serde_json::to_value(answer)?)
}

/// A harness's tools (registering, reloading, importing or removing what it
/// holds) are the worker's own calls and `tools_harness_import`'s, never a
/// relayed one's.
fn relayable(request: &vendetta_harness::rpc::Request) -> Result<()> {
    use vendetta_harness::rpc::Request;
    if matches!(
        request,
        Request::ToolsRegister(_) | Request::ToolsReload(_) | Request::ToolsImport(_)
    ) {
        anyhow::bail!(
            "harness_call does not carry a harness's tools calls; use tools_harness_import"
        );
    }
    Ok(())
}

/// What the harnesses on this host hold of the owner's skills and servers, or
/// the removal of what the owner confirmed (`vendetta skill import`, `mcp
/// import`): the owner's, at their terminal, list included. No agent and no
/// plugin calls it, one that relays the owner's decisions neither.
fn tools_harness_import(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    use vendetta_harness::wire::ImportRequest;
    control.require_terminal_owner_alone(name)?;
    let call: ToolsHarnessImport = serde_json::from_value(arguments)?;
    let request = match call.op.as_str() {
        "list" => ImportRequest::List,
        "remove" => ImportRequest::Remove {
            skills: call.skills,
            servers: call.servers,
            paths: call.paths.into_iter().map(Into::into).collect(),
        },
        other => {
            anyhow::bail!("invalid: tools_harness_import takes op list or remove, not {other}")
        }
    };
    let results =
        vendetta_agents::agents::harness_tools::import(call.harness.as_deref(), &request)?;
    Ok(serde_json::to_value(ToolsHarnessImported { results })?)
}

fn start_master(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let StartMaster {} = serde_json::from_value(arguments)?;
    Ok(serde_json::to_value(master_started(control)?)?)
}

fn master_started(control: &mut Control) -> Result<MasterStarted> {
    // Another worker runs the Master: it starts there, through the coordinator.
    if let vendetta_base::enrollment::MasterPlace::Elsewhere(_) =
        vendetta_base::enrollment::master_place()
    {
        let started = crate::worker::fleet::master_call("start_master", json!({}))?;
        return Ok(serde_json::from_value(started)?);
    }
    if let Some(why) = vendetta_agents::agents::master_start::elsewhere() {
        anyhow::bail!(why);
    }
    let (project, folder, settings) = vendetta_agents::agents::master_start::settings()?;
    // Another start, or this worker's scan confirming one, may hold the
    // lock: this one waits for it and then answers the Master it finds.
    let guard = vendetta_agents::agents::master_start::Guard::wait(
        control.terminals.socket(),
        &project,
        vendetta_agents::agents::master_start::START_WAIT,
    )?;
    if let Some((_, pane)) = control.master_candidate(&project)? {
        return Control::master_result(&project, &pane, false);
    }
    let sessions = control.discover_sessions()?;
    let mut matching = sessions
        .iter()
        .filter(|session| session.tmux_session_name == project);
    let selected = matching.next();
    ensure!(matching.next().is_none(), "Ambiguous Master tmux sessions");
    // Recheck after discovery, while the shared launch lock is held.
    if let Some((_, pane)) = control.master_candidate(&project)? {
        return Control::master_result(&project, &pane, false);
    }
    let destination = match selected {
        Some(session) => LaunchDestination::Existing {
            server: &session.server,
            session_id: &session.tmux_session_id,
        },
        None => LaunchDestination::New { name: &project },
    };
    let cwd = folder.to_str().context("Invalid Master cwd")?;
    let command = vendetta_agents::agents::master_start::command(&settings, &folder, None)?;
    let command: Vec<&str> = command.iter().map(String::as_str).collect();
    let receipt =
        control
            .terminals
            .launch_master_command(&guard, &project, cwd, destination, &command)?;
    let target = receipt.target;
    let (session, rest) = target.split_once(':').context("Invalid launch target")?;
    let (window, pane) = rest.split_once('.').context("Invalid launch target")?;
    Ok(MasterStarted {
        tmux_session_id: session.to_owned(),
        window: window.to_owned(),
        pane: pane.to_owned(),
        server_key: receipt.server_key,
        project: Some(project),
        created: true,
        target,
        receipt: Default::default(),
    })
}

/// The command feed's prompt from another worker, for this worker's Master:
/// only through the coordinator's link. `{refused?}`.
fn master_feed(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    anyhow::ensure!(
        control.is_coordinator_link(),
        "master_feed is the coordinator's link's"
    );
    let feed: MasterFeed = serde_json::from_value(arguments)?;
    anyhow::ensure!(
        feed.name == vendetta_agents::agents::command_feed::NAME,
        "Not the command feed: {}",
        feed.name
    );
    Ok(serde_json::to_value(Told {
        refused: control.tell_master(&feed.text, &feed.name),
    })?)
}

fn confirm_master_start(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ConfirmMasterStart = serde_json::from_value(arguments)?;
    let guard = vendetta_agents::agents::master_start::Guard::acquire(
        control.terminals.socket(),
        &args.project,
    )?;
    // Most sends find their Master's start long settled: nothing to confirm, and
    // `send_message` makes its own checks.
    if guard.settled()? {
        return Ok(serde_json::to_value(Confirmed { confirmed: true })?);
    }
    let (id, pane) = control
        .master_candidate(&args.project)?
        .context("Master disappeared before startup confirmation")?;
    ensure!(
        id == args.id && pane.server == args.server_key && pane.location().target == args.target,
        "Master identity changed before startup confirmation"
    );
    let (_, agent) = control.resolve(&id)?;
    ensure!(
        !vendetta_agents::agents::harness::capabilities(agent.provider.as_str()).transcripts
            || !agent.session_id.is_empty(),
        "Master conversation is unknown"
    );
    control.prompt_preflight(&id, true, false)?;
    let (current, _) = control
        .master_candidate(&args.project)?
        .context("Master disappeared before startup confirmation")?;
    ensure!(current == id, "Master changed before startup confirmation");
    guard.confirm(&control.master_receipt(&pane.location())?)?;
    Ok(serde_json::to_value(Confirmed { confirmed: true })?)
}

fn create_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let mut args: CreateAgent = serde_json::from_value(arguments)?;
    super::projects::refuse_unplaced(&args)?;
    vendetta_base::settings::person::refuse_host("an agent")?;
    vendetta_base::settings::sandboxes::refuse_clone(&args.cwd)?;
    // An agent's create runs under the workflows of its own project: their
    // default harness, team settings, and limits.
    // Who creates it, found once: each lookup lists the agents.
    let creator_key = control.creator()?;
    let team_creator_key = control.team_creator_of(creator_key.clone());
    let team_creator = team_creator_key.is_some();
    let creator = if team_creator {
        control.calling_agent()
    } else {
        None
    };
    let workflow_project = creator
        .as_ref()
        .and_then(|entry| entry["project"].as_str())
        .map(str::to_owned)
        .or_else(|| (!args.project.is_empty()).then(|| args.project.clone()));
    let workflow = workflow_project
        .as_deref()
        .filter(|_| team_creator)
        .map(vendetta_projects::workflows::resolve::team_settings)
        .unwrap_or_default();
    if creator.is_some() {
        super::workflows::check_create(control, &workflow, args.manager)?;
    }
    // A named role some workflow applying there declares.
    let role = match args.role.as_deref().map(str::trim) {
        Some(name) => {
            let project = workflow_project.as_deref().unwrap_or_default();
            let (_, role) = vendetta_projects::workflows::resolve::named_role(project, name).with_context(|| {
                format!("No workflow applying in {project} declares the role {name}; `vendetta workflow list` shows yours")
            })?;
            Some((name.to_owned(), role))
        }
        None => None,
    };
    let role_harness = role
        .as_ref()
        .and_then(|(_, role)| role.team.harness.clone());
    let provider = match (args.provider.take(), args.session_profile.as_ref()) {
        (Some(provider), _) => provider,
        (None, Some(profile)) => profile.provider.as_str().to_owned(),
        (None, None) => match role_harness
            .or_else(|| workflow.harness.as_ref().map(|origin| origin.value.clone()))
        {
            Some(harness)
                if vendetta_base::harnesses::id_of(&harness).is_some_and(|id| {
                    vendetta_agents::agents::harness::capabilities(id).launchable
                }) =>
            {
                harness
            }
            _ => vendetta_agents::agents::harnesses::default_provider()?.to_string(),
        },
    };
    // A harness whose plugin is starting is waited for, as its launch is.
    if vendetta_base::harnesses::get(&provider).is_none() {
        let _ = vendetta_agents::agents::harness_link::held(&provider);
    }
    let Some(provider) = vendetta_base::harnesses::id_of(&provider)
        .filter(|p| vendetta_agents::agents::harness::capabilities(p).launchable)
    else {
        bail!("Unsupported provider");
    };
    ensure!(
        args.session_profile
            .as_ref()
            .is_none_or(|p| provider == p.provider.as_str()),
        "Session capability profile provider does not match launch provider"
    );
    if let Some(profile) = &args.session_profile {
        vendetta_agents::agents::session_profiles::validate(profile)?;
    }
    let named = name_arguments(provider, args.name.as_deref())?;
    let named: Vec<&str> = named.iter().map(String::as_str).collect();
    // An agent another starts joins its team, muted: the caller becomes a
    // manager if it was not one. One the call names a manager for joins
    // that team instead.
    let manager = match args.managed_by.take() {
        Some(named) => Some(control.named_manager(&named, args.placement)?),
        None => team_creator_key,
    };
    if args.manager {
        ensure!(
            args.placement != Placement::Terminal,
            "A manager starts in its project's Agents tab, not a terminal window"
        );
        ensure!(
            args.task
                .as_ref()
                .is_none_or(|task| task.len() <= MAX_TASK && vendetta_protocol::plain(task)),
            "A manager's request is at most {MAX_TASK} bytes of text"
        );
        control.checked_listed(&args.members)?;
        // Refuses the members a team cannot take before anything
        // starts: an agent's new manager joins its team.
        let mut trial = vendetta_agents::agents::teams::current().as_ref().clone();
        if let Some(launcher) = &manager {
            trial.assign(launcher, &["\0new manager".to_owned()])?;
        }
        trial.assign("\0new manager", &args.members)?;
    } else {
        ensure!(
            args.members.is_empty() && args.task.is_none() && args.team.is_empty(),
            "Only a manager takes members, a request, and its team's model and effort"
        );
    }
    ensure!(
        !args.manager || args.prompt.is_none(),
        "A manager's first message is its request (task)"
    );
    ensure!(
        !args.defer_prompt || args.placement != Placement::Terminal,
        "Only an agent in its project's Agents tab defers its first message"
    );
    ensure!(
        args.prompt
            .as_ref()
            .is_none_or(|prompt| vendetta_protocol::text_ok(prompt, MAX_TASK)),
        "A first message is 1 to {MAX_TASK} bytes of text"
    );
    ensure!(
        args.prompt.is_none() || args.placement != Placement::Terminal,
        "A first message needs the project's Agents tab, not a terminal window"
    );
    ensure!(
        args.images.len() <= 10,
        "A first message carries at most ten photos"
    );
    // Photos go with the brief, which `deliver_first` sends.
    ensure!(
        args.images.is_empty() || !args.manager || args.defer_prompt,
        "A manager's photos go with a deferred brief"
    );
    ensure!(
        args.images.is_empty() || args.placement != Placement::Terminal,
        "A first message needs the project's Agents tab, not a terminal window"
    );
    // Checked before anything starts.
    let images = args
        .images
        .iter()
        .map(|image| decode_image(&image.mime_type, &image.data))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        !args.ephemeral || args.placement != Placement::Terminal,
        "An ephemeral agent starts in its project's Agents tab, not a terminal window"
    );
    for (name, choice) in &args.team {
        let team_provider = vendetta_agents::agents::harnesses::launchable(Some(name))?;
        vendetta_agents::agents::harnesses::arguments(&team_provider, choice)?;
    }
    // The login it starts on, placement rules on this host applied: before a
    // chat's folder is made.
    let logins = vendetta_projects::rules::resolve(
        vendetta_protocol::rpc::projects::HOST,
        provider,
        args.login,
    )?;
    // Without a project or cwd, a chat: in Chats, in a folder of its own,
    // made only once everything else is checked, and never for a check.
    let chat = args.cwd.is_empty() && args.project.is_empty();
    if args.check_only && chat {
        if args.placement != Placement::Terminal {
            args.project = vendetta_protocol::CHATS.into();
        }
    } else if args.placement == Placement::Terminal {
        if args.cwd.is_empty() {
            args.cwd = vendetta_agents::agents::chats::new_folder(args.name.as_deref())?;
        }
    } else {
        let named = !args.project.is_empty();
        (args.project, args.cwd) =
            vendetta_agents::agents::chats::place(&args.project, &args.cwd, args.name.as_deref())?;
        // Started by its folder alone, it opens in its project record's
        // session, which the repository's worktrees share.
        if !named
            && args.project != vendetta_protocol::CHATS
            && let Some(name) = vendetta_projects::projects::registry::shown_name(&args.cwd)
        {
            args.project = name;
        }
    }
    ensure!(
        !args.ephemeral
            || !vendetta_agents::agents::master_start::is_master(
                control.master_project(),
                &args.project,
                &args.cwd,
            ),
        "The Master is never ephemeral"
    );
    let cwd = Path::new(&args.cwd);
    ensure!(
        (args.check_only && chat)
            || (cwd.is_absolute() && cwd.is_dir() && !args.cwd.chars().any(char::is_control)),
        "cwd must be an existing absolute directory"
    );
    let launcher = creator_key;
    // The role's model and effort for this provider, under what the create names.
    let of_role = role
        .as_ref()
        .and_then(|(_, role)| role.team.providers.get(provider))
        .cloned()
        .unwrap_or_default();
    let chosen = vendetta_agents::agents::harnesses::Choice {
        model: args.model.take().or(of_role.model),
        effort: args.effort.take().or(of_role.effort),
    };
    // An agent its manager starts runs as the owner configured for
    // teams, but for what its profile names.
    let choice = match &manager {
        Some(launcher) => {
            let teams = vendetta_agents::agents::teams::current();
            let mut choice = vendetta_agents::agents::harnesses::team_choice(
                provider,
                chosen.clone(),
                teams.choice(launcher, provider),
                workflow_project.as_deref(),
            );
            if args
                .session_profile
                .as_ref()
                .is_some_and(|p| p.model.is_some())
            {
                choice.model = chosen.model;
            }
            choice
        }
        _ => chosen,
    };
    vendetta_agents::agents::harnesses::arguments(provider, &choice)?;
    let login = logins.pick();
    if args.check_only {
        ensure!(
            args.placement == Placement::Terminal
                || (!args.project.is_empty() && !args.project.chars().any(char::is_control)),
            "Invalid project label"
        );
        return Ok(serde_json::to_value(Created::Checked(Checked {
            checked: true,
            sandbox: None,
        }))?);
    }
    if args.placement == Placement::Terminal {
        // Outside tmux, the project is the directory's git root.
        ensure!(
            args.project.is_empty(),
            "Terminal placement takes its project from cwd; omit project"
        );
        let launch_token = vendetta_agents::agents::logins::with(logins, || {
            vendetta_agents::agents::terminal::launch(
                provider,
                &args.cwd,
                args.session_profile.as_ref(),
                &choice,
                &named,
            )
        })?;
        return Ok(serde_json::to_value(Created::Launched(Box::new(
            Launched::Terminal(InTerminal {
                project: discovery::project(&args.cwd),
                cwd: args.cwd,
                provider: provider.to_string(),
                launch_token,
                next: NEXT.into(),
                login,
            }),
        )))?);
    }
    ensure!(
        !args.project.is_empty() && !args.project.chars().any(char::is_control),
        "Invalid project label"
    );
    // A harness that takes the owner's workflows at launch starts with
    // them, as the agent it will be: a manager, a member, or neither.
    use vendetta_protocol::rpc::workflows::Role;
    let new_roles = match (args.manager, manager.is_some()) {
        (true, true) => vec![Role::Manager, Role::Member],
        (true, false) => vec![Role::Manager],
        (false, true) => vec![Role::Member],
        (false, false) => vec![Role::Agent],
    };
    let carried = vendetta_projects::workflows::launch::arguments(
        provider,
        &args.project,
        &new_roles,
        role.as_ref().map(|(name, _)| name.as_str()),
    );
    let named: Vec<&str> = named
        .iter()
        .copied()
        .chain(
            carried
                .iter()
                .flat_map(|(arguments, _)| arguments.iter().map(String::as_str)),
        )
        .collect();
    let destination = LaunchDestination::New {
        name: &args.project,
    };
    let terminals = control.terminals.preferring(args.terminal.clone());
    // In its team from its launch: no reader sees it without its manager
    // while its team and mute are saved.
    let joining = manager
        .as_deref()
        .map(|manager| vendetta_agents::agents::joining::begin(manager, true));
    let receipt = vendetta_agents::agents::logins::with(logins, || match &args.session_profile {
        Some(profile) => {
            terminals.launch_profile(provider, &args.cwd, destination, profile, &choice, &named)
        }
        None => terminals.launch_agent(provider, &args.cwd, destination, &choice, &named),
    })?;
    // What launched it is not worth failing a launch.
    if let Some(launcher) = &launcher {
        let origin = vendetta_agents::agents::launch::Origin {
            agent: Some(launcher.clone()),
            schedule: None,
        };
        let _ =
            vendetta_agents::agents::launch::record_origin(&*control.terminals, &receipt, &origin);
    }
    // The agent is the pane's process until discovery says otherwise.
    let started = control
        .terminals
        .master_receipt(&receipt.location())
        .map(|root| {
            process_key(
                vendetta_ui_common::process::boot_id(),
                provider,
                root.pane_pid,
                &root.pane_start,
            )
        });
    if let (Some(joining), Ok(key)) = (&joining, &started) {
        joining.keyed(key);
        joining.test_hold();
    }
    if let (Some((_, digest)), Ok(key)) = (&carried, &started) {
        vendetta_projects::workflows::launch::carried(key, digest);
    }
    // A name its harness takes no flag for, in the names store, as a rename
    // gives it: on its process until its provider names the conversation.
    let name_error = match (args.name.as_deref(), &started) {
        (Some(name), Ok(key))
            if !vendetta_agents::agents::harness::capabilities(provider).names_at_launch =>
        {
            vendetta_agents::agents::names::set(key, name)
                .err()
                .map(|error| format!("{error:#}"))
        }
        (Some(_), Err(_))
            if !vendetta_agents::agents::harness::capabilities(provider).names_at_launch =>
        {
            Some("The agent's process is unknown, so its name was not saved".into())
        }
        _ => None,
    };
    // Its named role, before its first message reads it.
    let role_error = match (&role, &started) {
        (Some((name, _)), Ok(key)) => vendetta_projects::workflows::assigned::set(key, name)
            .err()
            .map(|error| format!("{error:#}")),
        (Some(_), Err(_)) => {
            Some("The agent's process is unknown, so its role was not saved".into())
        }
        (None, _) => None,
    };
    let mut briefing = None;
    let mut muted = false;
    let mut joined = None;
    if args.manager {
        let key = started.as_ref().map_err(|error| {
                anyhow::anyhow!(
                    "The manager started in {}, but its process is unknown, so it has no team; inspect it before trying again: {error:#}",
                    receipt.target
                )
            })?;
        // An agent's new manager joins its team, muted, as members do.
        let above = manager.as_ref();
        vendetta_agents::agents::teams::update(|teams| {
                teams.assign(key, &args.members)?;
                for (name, choice) in &args.team {
                    teams.set_choice(key, name, choice.clone())?;
                }
                if let Some(above) = above {
                    teams.assign(above, std::slice::from_ref(key))?;
                }
                Ok(())
            })
            .map_err(
                |error| {
                    anyhow::anyhow!(
                        "The manager started in {}, but its team was not saved; inspect it before trying again: {error:#}",
                        receipt.target
                    )
                },
            )?;
        if let Some(above) = above {
            joined = Some(Ok(()));
            if !control.is_coordinator_link() {
                control.tell_new_member(above, key, launcher.as_deref());
            }
            muted = vendetta_agents::agents::mutes::update(|mutes| {
                vendetta_agents::agents::mutes::set(mutes, std::slice::from_ref(key), true)
            })
            .is_ok();
        }
        // A deferred one is the caller's to deliver, with its request.
        if !args.defer_prompt {
            briefing = Some(control.brief_manager(
                &receipt,
                key,
                &args.project,
                &args.members,
                args.task.as_deref(),
            ));
        }
    }
    let mut prompted = None;
    if !args.manager
        && let (Some(team_manager), Ok(key)) = (&manager, &started)
    {
        // An agent its manager starts joins the team, muted: the
        // manager relays what matters. Not worth failing the launch.
        let keys = std::slice::from_ref(key);
        let change =
            vendetta_agents::agents::teams::update(|teams| teams.assign(team_manager, keys));
        if let Ok(change) = &change {
            muted = vendetta_agents::agents::mutes::update(|mutes| {
                vendetta_agents::agents::mutes::set(mutes, keys, true)
            })
            .is_ok();
            // A manager the call named, not the caller, hears of it; the
            // worker that asked through the coordinator tells its own.
            if launcher.as_deref() != Some(team_manager.as_str()) && !control.is_coordinator_link()
            {
                let listed = control.known(&[team_manager.clone(), key.clone()]);
                let _ = control.joined(team_manager, listed, change, launcher.as_deref());
            }
        }
        joined = Some(change.map(|_| ()).map_err(|error| format!("{error:#}")));
    }
    drop(joining);
    // Ephemeral from its start, before anything it is sent.
    let ephemeral = args.ephemeral
        && match &started {
            Ok(key) => vendetta_agents::agents::kept::EPHEMERAL
                .update(|ephemeral| {
                    vendetta_agents::agents::kept::set(ephemeral, std::slice::from_ref(key), true)
                })
                .is_ok(),
            Err(_) => false,
        };
    // The caller's first message, once the agent takes input; a deferred
    // one is the caller's to deliver.
    if !args.defer_prompt && (args.prompt.is_some() || !images.is_empty()) {
        let prompt = args.prompt.as_deref().unwrap_or_default();
        prompted = Some(match &started {
            Ok(key) => control.first_prompt(&receipt, key, prompt, provider, images),
            Err(error) => (
                String::new(),
                super::Handoff::NotSent(format!(
                    "The agent's process is unknown, so the first message was not sent: {error:#}"
                )),
            ),
        });
    }
    let target = receipt.target.clone();
    let (session, rest) = target.split_once(':').context("Invalid launch target")?;
    let (window, pane) = rest.split_once('.').context("Invalid launch target")?;
    let mut launched = Managed {
        target: target.clone(),
        tmux_session_id: session.into(),
        window: window.into(),
        pane: pane.into(),
        project: args.project,
        provider: provider.to_string(),
        launch_token: receipt.launch_token,
        server_key: receipt.server_key,
        muted,
        ephemeral,
        next: NEXT.into(),
        login,
        process_key: started.ok(),
        conversation_key: None,
        prompted: None,
        prompt_error: None,
        prompt_held: false,
        brief_held: false,
        manager: args.manager,
        briefed: None,
        brief_error: None,
        team: joined.as_ref().map(Result::is_ok),
        team_error: joined.and_then(Result::err),
        role_error,
        name_error,
        sandbox: None,
        shared: None,
    };
    if let Some((conversation, sent)) = prompted {
        if !conversation.is_empty() {
            launched.conversation_key = Some(conversation);
        }
        match sent {
            super::Handoff::Sent => launched.prompted = Some(true),
            super::Handoff::Held => launched.prompt_held = true,
            super::Handoff::NotSent(why) => {
                launched.prompted = Some(false);
                launched.prompt_error = Some(why);
            }
        }
    }
    if let Some((conversation, briefed)) = briefing {
        launched.conversation_key = Some(conversation);
        match briefed {
            super::Handoff::Sent => launched.briefed = Some(true),
            super::Handoff::Held => launched.brief_held = true,
            super::Handoff::NotSent(why) => {
                launched.briefed = Some(false);
                launched.brief_error = Some(why);
            }
        }
    }
    Ok(serde_json::to_value(Created::Launched(Box::new(
        Launched::Managed(Box::new(launched)),
    )))?)
}

/// What a launch's receipt tells its caller to do next.
const NEXT: &str =
    "Call list_agents after startup; human trust/setup prompts may require intervention";

fn resume_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: ResumeAgent = serde_json::from_value(arguments)?;
    ensure!(
        !control.resumed.contains(&args.id),
        "This history entry has already been resumed by this connection"
    );
    let current = control.resumable(&args.id)?;
    let (conversation, process) = entry_keys(&current);
    // A declared conversation is the owner's to start, as start_declared; one
    // stopped while idle starts again for anyone who prompts it.
    let declared = if vendetta_agents::agents::bindings::is_declared(&conversation, &process) {
        match control.owner_check() {
            Ok(()) => {
                vendetta_agents::agents::bindings::claim_owner_resume(&[&conversation, &process])?
            }
            Err(why @ Refusal::Starting) => bail!("{why}"),
            Err(why) => {
                match vendetta_agents::agents::bindings::claim_wake(&[&conversation, &process])? {
                    Some(claim) => Some(claim),
                    None => bail!(
                        "declared: its project's vendetta.toml runs it; the owner starts it from the chooser or the app (start_declared): {why}"
                    ),
                }
            }
        }
    } else {
        None
    };
    // Claim before dispatch, including errors whose launch outcome is unknown.
    control.resumed.insert(args.id);
    let receipt = control.resume_now(&current, &conversation);
    if let Some(claim) = &declared {
        let failed = receipt
            .as_ref()
            .err()
            .map(|error| format!("the owner's resume may have started it ({error:#})"));
        let _ = vendetta_agents::agents::bindings::settle_owner_resume(claim, failed);
    }
    let receipt = receipt?;
    Ok(serde_json::to_value(Resumed {
        target: receipt.target,
        server_key: receipt.server_key,
        launch_token: receipt.launch_token,
        next: "Call list_agents after startup".into(),
        ..Resumed::default()
    })?)
}

/// A history entry's conversation and process keys.
fn entry_keys(entry: &history::Entry) -> (String, String) {
    (
        conversation_key(
            &entry.boot,
            &entry.provider,
            entry.pid,
            &entry.process_start,
            &entry.session_id,
        ),
        process_key(
            &entry.boot,
            &entry.provider,
            entry.pid,
            &entry.process_start,
        ),
    )
}

/// A conversation that does not resume, and why, for a group's keeper.
#[derive(Debug)]
struct NotResumed {
    why: Why,
    error: anyhow::Error,
}

impl std::fmt::Display for NotResumed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.error)
    }
}

impl std::error::Error for NotResumed {}

fn not_resumed(why: Why, error: impl Into<anyhow::Error>) -> anyhow::Error {
    let error = error.into();
    NotResumed { why, error }.into()
}

impl Control {
    /// The exited conversation history handle `id` names, as it is now, once
    /// it may start here.
    fn resumable(&mut self, id: &str) -> Result<history::Entry> {
        let entry = self
            .archives
            .get(id)
            .context("Unknown history handle; call list_history first")?
            .clone();
        // Outside a read's scope the scan is fresh: whether it still runs is
        // never read from a scan that may hold a process since ended.
        let (_, panes) = self.snapshot()?;
        // Every journal of the conversation, of any age, not only the newest
        // week a listing reads, as its handle may have come from a
        // `conversation_key` listing.
        let key = vendetta_agents::agents::lifecycle::conversation(&entry);
        let current = history::refresh_conversations(&panes, &self.unplaced, &[key.as_str()])
            .into_iter()
            .find(|current| {
                current.agent_key() == entry.agent_key() && current.session_id == entry.session_id
            })
            .ok_or_else(|| {
                not_resumed(
                    Why::Gone,
                    anyhow::anyhow!(
                        "This conversation can't be resumed: its history record or its transcript is gone"
                    ),
                )
            })?;
        let runs = !current.exited
            || panes
                .iter()
                .flat_map(|pane| &pane.agents)
                .chain(self.unplaced.iter().map(|found| &found.agent))
                .any(|agent| {
                    agent.provider == current.provider
                        && !current.session_id.is_empty()
                        && agent.session_id == current.session_id
                });
        if runs {
            let error = anyhow::anyhow!("Conversation is already running");
            return Err(not_resumed(Why::Starting, error));
        }
        // Placement rules on this host, for the logins it starts on again.
        vendetta_projects::rules::check(
            vendetta_protocol::rpc::projects::HOST,
            &current.provider,
            &vendetta_agents::agents::launch::resumed_logins(&current),
        )
        .map_err(|error| not_resumed(Why::Exited, error))?;
        Ok(current)
    }

    /// Starts `entry`'s conversation again, whose start is claimed.
    fn resume_now(
        &mut self,
        entry: &history::Entry,
        conversation: &str,
    ) -> Result<vendetta_agents::terminals::terminal::LaunchReceipt> {
        vendetta_agents::agents::restarts::starts(conversation, false);
        let receipt = self.terminals.restore(entry);
        if receipt.is_err() {
            // Nothing to wait for; what may have started is listed as it is.
            vendetta_agents::agents::restarts::came(conversation);
        }
        receipt
    }

    /// Resumes the conversation history handle `id` names for a group's ask,
    /// which brings `word`; or why it did not. An error when that is not known.
    pub(super) fn resume_for_group(
        &mut self,
        id: &str,
        word: Option<Resume>,
    ) -> Result<Result<(), Why>> {
        let refused = |error: anyhow::Error| match error.downcast::<NotResumed>() {
            Ok(not) => {
                eprintln!("Group turns: a member did not start again: {not}");
                Ok(Err(not.why))
            }
            Err(error) => Err(error),
        };
        let current = match self.resumable(id) {
            Ok(current) => current,
            Err(error) => return refused(error),
        };
        let (conversation, process) = entry_keys(&current);
        let keys = [conversation.as_str(), process.as_str()];
        let claim = match vendetta_agents::agents::bindings::claim_start(&keys, word)? {
            Ok(claim) => claim,
            Err(why) => return Ok(Err(why)),
        };
        let Err(error) = self.resume_now(&current, &conversation) else {
            return Ok(Ok(()));
        };
        let under_way = error.is::<vendetta_agents::agents::launch::UnderWay>();
        if let Some(claim) = claim {
            let _ = if under_way {
                claim.undo()
            } else {
                claim.settle(Some(format!(
                    "a group's turn may have started it ({error:#})"
                )))
            };
        }
        let why = if under_way {
            Why::Starting
        } else {
            Why::Exited
        };
        refused(not_resumed(why, error))
    }
}

/// The longest request a new manager's brief carries.
const MAX_TASK: usize = 32 * 1024;

fn deliver_first(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let args: DeliverFirst = serde_json::from_value(arguments)?;
    ensure!(!args.agent.is_empty(), "Missing agent");
    ensure!(
        (1..=15_000).contains(&args.wait_ms),
        "wait_ms must be between 1 and 15000"
    );
    ensure!(
        args.prompt
            .as_ref()
            .is_none_or(|prompt| vendetta_protocol::text_ok(prompt, MAX_TASK)),
        "A first message is 1 to {MAX_TASK} bytes of text"
    );
    ensure!(
        args.images.len() <= 10,
        "A first message carries at most ten photos"
    );
    let images = args
        .images
        .iter()
        .map(|image| decode_image(&image.mime_type, &image.data))
        .collect::<Result<Vec<_>>>()?;
    let pane = args.server_key.as_deref().zip(args.pane.as_deref());
    let delivered = control.deliver_first(
        &args.agent,
        pane,
        args.prompt.as_deref(),
        &images,
        args.brief,
        Duration::from_millis(args.wait_ms),
    );
    Ok(serde_json::to_value(delivered)?)
}

#[cfg(test)]
mod tests {
    use super::Control;
    use vendetta_harness::{
        rpc::Request,
        wire::{ImportRequest, RegisterRequest, ReloadRequest},
    };

    #[test]
    fn an_agent_that_did_not_start_again_is_not_waited_for() {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let socket = dir.path().join("no-tmux");
        let host = vendetta_agents::terminals::terminal::open(Some(socket)).unwrap();
        let entry = crate::test_support::exited_entry(dir.path());
        Control::new(host).resume_now(&entry, "gone").unwrap_err();
        assert!(!vendetta_agents::agents::restarts::is_coming("gone", false));
    }

    #[test]
    fn a_relayed_harness_call_never_carries_a_tools_call() {
        for request in [
            Request::ToolsImport(ImportRequest::Remove {
                skills: vec!["x".into()],
                servers: vec![],
                paths: vec![],
            }),
            Request::ToolsImport(ImportRequest::List),
            Request::ToolsRegister(RegisterRequest {
                target: "host".into(),
                dir: "/tmp/x".into(),
                gone: false,
            }),
            Request::ToolsReload(ReloadRequest {
                target: "host".into(),
                dir: "/tmp/x".into(),
                revision: 1,
                skills: "sha256:0".into(),
                gateway: true,
            }),
        ] {
            assert!(super::relayable(&request).is_err());
        }
        assert!(super::relayable(&Request::Hello).is_ok());
    }
}
