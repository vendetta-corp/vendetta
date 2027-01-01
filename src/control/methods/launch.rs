//! Creating and resuming agents, and starting the Master.

use super::*;
use vendetta_protocol::prompt_lines::Own;
use vendetta_protocol::rpc::control::{
    ConfirmMasterStart, Confirmed, HarnessAnswer, HarnessCall, HarnessLimits, LimitsHere,
    MasterFeed, Told, ToolsHarnessImport, ToolsHarnessImported,
};
use vendetta_protocol::rpc::launch::{
    Checked, CreateAgent, Created, DeliverFirst, InTerminal, Launched, Managed, Placement,
    ResumeAgent, Resumed,
};
use vendetta_protocol::rpc::people::{MasterStarted, StartMaster};
use vendetta_protocol::rpc::workflows::Settings;

pub(super) const METHODS: &[Method] = &[
    ("start_master", start_master),
    ("master_feed", master_feed),
    ("confirm_master_start", confirm_master_start),
    ("create_agent", create_agent),
    ("resume_agent", resume_agent),
    ("deliver_first", deliver_first),
    ("harness_call", harness_call),
    ("harness_limits", harness_limits),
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

/// A harness's limits as it last read them; the fleet's are added where the
/// call is routed. For the owner's own workers alone, over the link too.
fn harness_limits(control: &mut Control, name: &str, arguments: Value) -> Result<Value> {
    use vendetta_harness::wire::{AccountLimits, LiveLimits};
    control.require_not_agent(name)?;
    anyhow::ensure!(
        !control.is_coordinator_link() || control.is_linked_owner(),
        "owner_only: {name} is only for the owner's workers"
    );
    let asked: HarnessLimits = serde_json::from_value(arguments)?;
    let live = LiveLimits {
        current: AccountLimits::default(),
        config: None,
        readings: Vec::new(),
    };
    // One that does not run here, or knows no limits, is no error of the listing's.
    let read = vendetta_agents::agents::harness_link::link(&asked.harness)
        .and_then(|link| link.get().live_limits(&live));
    let (limits, email) = read.map_or((None, None), |read| (Some(read.limits), read.email));
    Ok(serde_json::to_value(LimitsHere {
        limits,
        email,
        ..LimitsHere::default()
    })?)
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
    let start = || {
        vendetta_agents::agents::launch::fresh_master(
            &*control.terminals,
            &guard,
            &settings,
            cwd,
            destination,
        )
    };
    let receipt = match vendetta_agents::agents::master_start::harness(&settings)? {
        // On the login a create of its harness takes here.
        Some(harness) => {
            let host = vendetta_protocol::rpc::projects::HOST;
            let taken = vendetta_projects::rules::resolve(host, &harness, None)?;
            vendetta_agents::agents::logins::with(taken, start)?
        }
        None => start()?,
    };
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
        feed.name == Own::CommandFeed.name(),
        "Not the command feed: {}",
        feed.name
    );
    Ok(serde_json::to_value(Told {
        refused: control.tell_master(&feed.text, Own::CommandFeed),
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
        !vendetta_agents::agents::harness::of(&agent).transcripts || !agent.session_id.is_empty(),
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

/// Why the computer Auto picked can't start this launch's harness, now.
pub(super) fn picked_refuses(args: &Value) -> Result<Option<String>> {
    let profile = args["session_profile"]["provider"].as_str();
    let provider = match args["provider"].as_str().or(profile) {
        Some(provider) => provider.to_owned(),
        None => vendetta_agents::agents::harnesses::default_provider()?.to_string(),
    };
    let login = serde_json::from_value(args["login"].clone())?;
    if let Some(refused) = vendetta_projects::startable::refused(&provider, login) {
        return Ok(Some(refused));
    }
    // Another computer starts the model the form shows.
    Ok(args["model"]
        .as_str()
        .filter(|model| {
            args["fit"] == true && vendetta_agents::agents::harnesses::lacks_login(&provider, model)
        })
        .map(|model| {
            format!(
                "{}: {provider} has no login for {model}",
                vendetta_protocol::rpc::projects::refusals::HARNESS_NOT_READY
            )
        }))
}

/// The harness of a launch that names none: its role's, the workflows' of its
/// creator's project, else the default.
fn unnamed_harness(role: Option<String>, workflow: &Settings) -> Result<String> {
    Ok(
        match role.or_else(|| workflow.harness.as_ref().map(|origin| origin.value.clone())) {
            Some(harness)
                if vendetta_base::harnesses::id_of(&harness).is_some_and(|id| {
                    vendetta_agents::agents::harness::capabilities(id).launchable
                }) =>
            {
                harness
            }
            _ => vendetta_agents::agents::harnesses::default_provider()?.to_string(),
        },
    )
}

/// The harness `create_agent` would start here for `args`, a launch by project
/// or a chat: found before Auto picks its computer, which may know other roles.
pub(crate) fn harness_of(control: &mut Control, args: &Value) -> Result<String> {
    let profile = args["session_profile"]["provider"].as_str();
    if let Some(named) = args["provider"].as_str().or(profile) {
        return Ok(named.to_owned());
    }
    let team_creator = control.team_creator()?.is_some();
    let creator = team_creator.then(|| control.calling_agent()).flatten();
    let named = |value: &Value| value.as_str().filter(|v| !v.is_empty()).map(str::to_owned);
    let project = match creator.and_then(|entry| named(&entry["project"])) {
        Some(project) => project,
        None => match (named(&args["project"]), args["project_id"].as_str()) {
            (Some(project), _) => project,
            // A chat's launch names no project.
            (None, Some(id)) if id != vendetta_protocol::rpc::projects::CHATS_ID => {
                vendetta_projects::projects::registry::records()?
                    .into_iter()
                    .find(|record| record.id == id)
                    .map(|record| record.name)
                    .unwrap_or_default()
            }
            (None, _) => String::new(),
        },
    };
    let role = match named(&args["role"]).as_deref().map(str::trim) {
        Some(name) => {
            let role = vendetta_projects::workflows::resolve::named_role(&project, name);
            let (_, role) = role.with_context(|| {
                format!(
                    "The role {name} isn't known on this computer, so neither is its harness: name one with --provider"
                )
            })?;
            role.team.harness
        }
        None => None,
    };
    let workflow = match team_creator {
        true => vendetta_projects::workflows::resolve::team_settings(&project),
        false => Settings::default(),
    };
    unnamed_harness(role, &workflow)
}

/// Whether a new agent starts headless (without a terminal) or regular (in a terminal).
/// An explicit call (`placement`) always wins and is refused where unsupported; an omitted
/// placement falls through role, team, and computer defaults, staying regular for the Master,
/// sandboxes, explicit `--terminal`, or harnesses that cannot run headless.
#[allow(clippy::too_many_arguments)]
pub(crate) fn resolve_headless(
    provider: &str,
    explicit: Option<Placement>,
    named_terminal: bool,
    is_master: bool,
    in_sandbox: bool,
    supports_headless: bool,
    role_headless: Option<bool>,
    team_headless: Option<bool>,
    computer_headless: bool,
) -> Result<bool> {
    match explicit {
        Some(Placement::Headless) => {
            ensure!(
                !in_sandbox,
                "sandbox_unsupported: a sandbox's agents can't run without a terminal yet"
            );
            ensure!(
                supports_headless,
                "{provider} agents can't run without a terminal. Nothing was started."
            );
            ensure!(
                !named_terminal,
                "An agent without a terminal takes none (terminal)"
            );
            ensure!(!is_master, "The Master runs in a terminal");
            Ok(true)
        }
        Some(Placement::Tmux | Placement::Terminal) => Ok(false),
        None => {
            if named_terminal || is_master || in_sandbox || !supports_headless {
                return Ok(false);
            }
            Ok(role_headless.or(team_headless).unwrap_or(computer_headless))
        }
    }
}

/// The launch `arguments` ask for. The iPhone app up to 1.1.1198 names only what
/// was picked in its form, and the rest it shows in `shown`: read as a form's
/// (`fit`) that names both.
fn launch_args(mut arguments: Value) -> Result<CreateAgent> {
    let shown = arguments
        .as_object_mut()
        .and_then(|args| args.remove("shown"));
    let mut args: CreateAgent = serde_json::from_value(arguments)?;
    if let Some(shown) = shown
        && args.managed_by.is_none()
        && args.session_profile.is_none()
    {
        let shown: vendetta_agents::agents::harnesses::Choice = serde_json::from_value(shown)?;
        args.model = args.model.or(shown.model);
        args.effort = args.effort.or(shown.effort);
        args.fit = true;
    }
    Ok(args)
}

fn create_agent(control: &mut Control, _name: &str, arguments: Value) -> Result<Value> {
    let mut args = launch_args(arguments)?;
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
        (None, None) => unnamed_harness(role_harness, &workflow)?,
    };
    // A harness whose plugin is starting is waited for, as its launch is.
    if vendetta_base::harnesses::get(&provider).is_none() {
        let _ = vendetta_agents::agents::harness_link::held(&provider);
    }
    let Some(provider) = vendetta_base::harnesses::id_of(&provider)
        .filter(|p| vendetta_agents::agents::harness::capabilities(p).launchable)
    else {
        return Err(vendetta_agents::agents::harnesses::unsupported(&provider));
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
    if let Some(chat) = &args.chat {
        vendetta_agents::agents::session_profiles::check_chat(chat)?;
    }
    if args.placement == Some(Placement::Headless) {
        ensure!(
            !vendetta_base::settings::sandboxes::inside(),
            "sandbox_unsupported: a sandbox's agents can't run without a terminal yet"
        );
        ensure!(
            vendetta_agents::agents::harness::capabilities(provider).headless,
            "{provider} agents can't run without a terminal. Nothing was started."
        );
        ensure!(
            args.terminal.is_none(),
            "An agent without a terminal takes none (terminal)"
        );
    }
    let named = name_arguments(provider, args.name.as_deref())?;
    let named: Vec<&str> = named.iter().map(String::as_str).collect();
    // An agent another starts joins its team, muted: the caller becomes a
    // manager if it was not one. One the call names a manager for joins
    // that team instead.
    let manager = match args.managed_by.take() {
        Some(named) => Some(control.named_manager(&named, args.placement.unwrap_or_default())?),
        None => team_creator_key,
    };
    if args.manager {
        ensure!(
            args.placement != Some(Placement::Terminal),
            "A manager starts in its project's Agents tab, not a terminal window"
        );
        ensure!(
            args.task
                .as_ref()
                .is_none_or(|task| task.len() <= MAX_TASK && vendetta_protocol::plain(task)),
            "A manager's request is at most {MAX_TASK} bytes of text"
        );
        args.members = super::team_ops::keys_of(&control.checked_listed(&args.members)?);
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
        !args.defer_prompt || args.placement != Some(Placement::Terminal),
        "Only an agent in its project's Agents tab defers its first message"
    );
    ensure!(
        args.prompt
            .as_ref()
            .is_none_or(|prompt| vendetta_protocol::text_ok(prompt, MAX_TASK)),
        "A first message is 1 to {MAX_TASK} bytes of text"
    );
    ensure!(
        args.prompt.is_none() || args.placement != Some(Placement::Terminal),
        "A first message needs the project's Agents tab, not a terminal window"
    );
    // Checked before anything starts.
    let images = decoded(&args.images)?;
    // Photos go with the brief, which `deliver_first` sends.
    ensure!(
        args.images.is_empty() || !args.manager || args.defer_prompt,
        "A manager's photos go with a deferred brief"
    );
    ensure!(
        args.images.is_empty() || args.placement != Some(Placement::Terminal),
        "A first message needs the project's Agents tab, not a terminal window"
    );
    ensure!(
        !args.ephemeral || args.placement != Some(Placement::Terminal),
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
        if args.placement != Some(Placement::Terminal) {
            args.project = vendetta_protocol::CHATS.into();
        }
    } else if args.placement == Some(Placement::Terminal) {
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
    let is_master = vendetta_agents::agents::master_start::is_master(
        control.master_project(),
        &args.project,
        &args.cwd,
    );
    ensure!(
        !args.ephemeral || !is_master,
        "The Master is never ephemeral"
    );
    let team_headless = manager.as_ref().and_then(|_| {
        let project = workflow_project
            .as_deref()
            .or_else(|| (!args.project.is_empty()).then_some(args.project.as_str()))
            .unwrap_or_default();
        vendetta_projects::workflows::resolve::team_settings(project)
            .headless
            .map(|origin| origin.value)
    });
    let headless = resolve_headless(
        provider,
        args.placement,
        args.terminal.is_some(),
        is_master,
        vendetta_base::settings::sandboxes::inside(),
        vendetta_agents::agents::harness::capabilities(provider).headless,
        role.as_ref().and_then(|(_, role)| role.team.headless),
        team_headless,
        vendetta_agents::agents::harnesses::default_headless(provider),
    )?;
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
    let named_choice = vendetta_agents::agents::harnesses::Choice {
        model: args.model.take(),
        effort: args.effort.take(),
    };
    let layers = [
        if args.fit {
            vendetta_agents::agents::harnesses::fitting(provider, named_choice)
        } else {
            named_choice
        },
        vendetta_agents::agents::harnesses::Choice {
            model: of_role.model,
            effort: of_role.effort,
        },
    ];
    let chosen = vendetta_agents::agents::harnesses::joined(provider, &layers);
    // An agent its manager starts runs as the owner configured for
    // teams, but for what its profile names.
    let choice = match &manager {
        Some(launcher) => {
            let teams = vendetta_agents::agents::teams::current();
            let mut choice = vendetta_agents::agents::harnesses::team_choice(
                provider,
                &layers,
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
    ensure!(
        args.placement == Some(Placement::Terminal)
            || (!args.project.is_empty() && !args.project.chars().any(char::is_control)),
        "Invalid project label"
    );
    // The first message is on the disk before anything starts, under its conversation's id: the
    // chat's, or one of its own when the call itself sends it.
    if let Some(chat) = &args.chat {
        super::conversation::inbox::refuse_used(control, provider, chat)?;
    }
    let has_first = args.prompt.is_some() || !images.is_empty();
    let now = !args.defer_prompt && !args.check_only;
    let sends_first = has_first && now;
    // A manager's is its brief, with or without a request.
    let saves_first = args.placement != Some(Placement::Terminal)
        && (sends_first || args.manager && now || args.save_first.is_some() && args.chat.is_some());
    let mut saved = None;
    if saves_first {
        if args.chat.is_none() {
            args.chat = Some(vendetta_protocol_rt::process::uuid()?);
        }
        if save_first(control, provider, &args, &images, manager.as_deref())? {
            saved.clone_from(&args.chat);
        }
    }
    if args.check_only {
        return Ok(serde_json::to_value(Created::Checked(Checked {
            checked: true,
            conversation_key: saved
                .map(|first| vendetta_protocol::conversation_key("", provider, 0, "", &first)),
            sandbox: None,
            place: None,
            run: None,
        }))?);
    }
    if args.placement == Some(Placement::Terminal) {
        // Outside tmux, the project is the directory's git root.
        ensure!(
            args.project.is_empty(),
            "Terminal placement takes its project from cwd; omit project"
        );
        let launch_token = vendetta_agents::agents::logins::with(logins, || {
            vendetta_agents::agents::session_profiles::for_chat(args.chat.take(), || {
                vendetta_agents::agents::terminal::launch(
                    provider,
                    &args.cwd,
                    args.session_profile.as_ref(),
                    &choice,
                    &named,
                )
            })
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
    // One that is saved needs no sender: it goes from the inbox.
    let first = (sends_first && saved.is_none())
        .then(|| control.sending_first())
        .transpose()?;
    let destination = LaunchDestination::New {
        name: &args.project,
    };
    let terminals = control.terminals.preferring(args.terminal.clone());
    let without = vendetta_agents::terminals::headless::Headless {
        terminals: &terminals,
        provider,
    };
    let host: &dyn Terminal = if headless { &without } else { &terminals };
    // In its team from its launch: no reader sees it without its manager
    // while its team and mute are saved.
    let joining = manager
        .as_deref()
        .map(|manager| vendetta_agents::agents::joining::begin(manager, true));
    let chat = args.chat.take();
    // Its first message waits for this launch, and ends with one that failed when nobody else
    // starts it.
    let mut launching = chat
        .as_deref()
        .map(|chat| super::conversation::inbox::Launching::of(chat, now && saved.is_some()));
    let receipt = vendetta_projects::workflows::launch::with_headless(
        headless,
        &args.project,
        &new_roles,
        role.as_ref().map(|(name, _)| name.as_str()),
        || {
            vendetta_agents::agents::logins::with(logins, || {
                vendetta_agents::agents::session_profiles::for_chat(chat, || {
                    match &args.session_profile {
                        Some(profile) => host.launch_profile(
                            provider,
                            &args.cwd,
                            destination,
                            profile,
                            &choice,
                            &named,
                        ),
                        None => {
                            host.launch_agent(provider, &args.cwd, destination, &choice, &named)
                        }
                    }
                })
            })
        },
    )?;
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
        .launched(&receipt)
        .inspect_err(|error| {
            eprintln!(
                "The process of the agent started in {} is unknown: {error:#}",
                receipt.target
            );
        })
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
        if !args.defer_prompt && saved.is_none() {
            briefing = Some(control.brief_manager(
                &receipt,
                key,
                &args.project,
                &args.members,
                args.task.as_deref(),
            ));
        }
    }
    if let (Ok(_), Some(launching)) = (&started, &mut launching) {
        launching.began();
    }
    if args.manager
        && now
        && let (Ok(key), Some(chat)) = (&started, &saved)
    {
        briefing = Some(control.saved_first(&receipt, key, provider, chat));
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
    if sends_first {
        let prompt = args.prompt.as_deref().unwrap_or_default();
        prompted = Some(match (&started, first, &saved) {
            (Ok(key), Some(first), _) => {
                first.first_prompt(&receipt, key, prompt, provider, images)
            }
            (Ok(key), None, Some(chat)) => control.saved_first(&receipt, key, provider, chat),
            (Ok(_), None, None) => unreachable!("an unsaved first message has its sender"),
            (Err(error), ..) => (
                String::new(),
                super::Handoff::NotSent(format!(
                    "The agent's process is unknown, so the first message was not sent: {error:#}"
                )),
            ),
        });
    }
    let target = receipt.target.clone();
    let (session, window, pane) = if headless {
        ("", "", "")
    } else {
        let (session, rest) = target.split_once(':').context("Invalid launch target")?;
        let (window, pane) = rest.split_once('.').context("Invalid launch target")?;
        (session, window, pane)
    };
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
        place: None,
        process_error: started.as_ref().err().map(|error| format!("{error:#}")),
        process_key: started.ok(),
        conversation_key: None,
        prompted: None,
        prompt_error: None,
        prompt_held: false,
        saved: saved.is_some(),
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

/// Saves the first message of `args` for its chat's conversation: whether it is saved.
fn save_first(
    control: &mut Control,
    provider: &str,
    args: &CreateAgent,
    images: &[vendetta_media::Image],
    above: Option<&str>,
) -> Result<bool> {
    let chat = args.chat.as_deref().context("Missing chat")?;
    let files = args.save_first.as_ref().map(|first| first.files.as_slice());
    let files = files.unwrap_or_default();
    let waits = args.check_only || args.defer_prompt;
    let save = |control: &mut Control, words: &str| {
        let first = (words, images, files);
        super::conversation::inbox::save_first(control, provider, (chat, chat), first, waits)
    };
    if !args.manager {
        return save(control, args.prompt.as_deref().unwrap_or_default());
    }
    let above = above.map(|above| (control.known(&[above.to_owned()]), true));
    let members = control.known(&args.members);
    let task = args.task.as_deref();
    control.as_brief(
        &args.project,
        &members,
        task,
        !images.is_empty(),
        above,
        save,
    )
}

/// [`save_first`] for a checked launch whose checkout is still to be cloned here: the key of the
/// conversation it is saved for.
pub(super) fn save_before_clone(control: &mut Control, args: Value) -> Result<Option<String>> {
    let above = match args["manager"] == true {
        true => control.create_manager(&args)?,
        false => None,
    };
    let args = launch_args(args)?;
    let (Some(chat), Some(_)) = (&args.chat, &args.save_first) else {
        return Ok(None);
    };
    vendetta_agents::agents::session_profiles::check_chat(chat)?;
    let provider = vendetta_agents::agents::harnesses::launchable(args.provider.as_deref())?;
    let images = decoded(&args.images)?;
    if !args.manager && args.prompt.is_none() && images.is_empty() {
        return Ok(None);
    }
    super::conversation::inbox::refuse_used(control, &provider, chat)?;
    Ok(
        save_first(control, &provider, &args, &images, above.as_deref())?
            .then(|| vendetta_protocol::conversation_key("", &provider, 0, "", chat)),
    )
}

/// The photos of a first message.
fn decoded(images: &[vendetta_protocol::MessageImage]) -> Result<Vec<vendetta_media::Image>> {
    ensure!(
        images.len() <= 10,
        "A first message carries at most ten photos"
    );
    images
        .iter()
        .map(|image| decode_image(&image.mime_type, &image.data))
        .collect()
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
    ensure!(
        args.cwd.is_none() || control.goes_on_with_a_chat()?,
        "owner_only: only the owner has a conversation go on in another folder"
    );
    let entry = control
        .archives
        .get(&args.id)
        .context("Unknown history handle; call list_history first")?
        .clone();
    // Outside a read's scope the scan is fresh: whether it still runs is
    // never read from a scan that may hold a process since ended.
    let (_, panes) = control.snapshot()?;
    // Every journal of the conversation, of any age, not only the newest
    // week a listing reads, as its handle may have come from a
    // `conversation_key` listing.
    let key = vendetta_agents::agents::lifecycle::conversation(&entry);
    let current = history::refresh_conversations(&panes, &control.unplaced, &[key.as_str()])
        .into_iter()
        .find(|current| {
            current.agent_key() == entry.agent_key() && current.session_id == entry.session_id
        })
        .context(
            "This conversation can't be resumed: its history record or its transcript is gone",
        )?;
    ensure!(current.exited, "Conversation is already running");
    ensure!(
        !panes
            .iter()
            .flat_map(|p| &p.agents)
            .chain(control.unplaced.iter().map(|found| &found.agent))
            .any(|agent| agent.provider == current.provider
                && !current.session_id.is_empty()
                && agent.session_id == current.session_id),
        "Conversation is already running"
    );
    // Placement rules on this host, for the logins it starts on again.
    vendetta_projects::rules::check(
        vendetta_protocol::rpc::projects::HOST,
        &current.provider,
        &vendetta_agents::agents::launch::resumed_logins(&current),
    )?;
    let conversation = conversation_key(
        &current.boot,
        &current.provider,
        current.pid,
        &current.process_start,
        &current.session_id,
    );
    // One that went on to another conversation is that one's.
    let process = match history::went_on(&current) {
        true => String::new(),
        false => current.process(),
    };
    // Whoever resumes a declared one ends its pause; the worker on its own and a
    // schedule's run only wake one stopped while idle.
    let keys = [conversation.as_str(), process.as_str()];
    let its_file = vendetta_agents::agents::bindings::declared_here(&conversation, &process);
    if let Some(cwd) = &args.cwd {
        ensure!(
            !vendetta_agents::agents::bindings::is_declared(&conversation, &process),
            "declared: its project's vendetta.toml says which folder it runs in"
        );
        // First: what fails from here on leaves it living there.
        vendetta_agents::agents::folders::save(&current.provider, &current.session_id, cwd)?;
    }
    let declared = if !its_file {
        None
    } else if control.schedule_runs()
        || control.worker_caller() && control.saved_owners != Some(true)
    {
        let claim = vendetta_agents::agents::bindings::claim_wake(&keys)?;
        ensure!(
            claim.is_some(),
            "declared: its project's vendetta.toml runs it, and it is paused, failed, or starting"
        );
        claim
    } else {
        vendetta_agents::agents::bindings::claim_resume(&keys)?
    };
    // Claim before dispatch, including errors whose launch outcome is unknown.
    control.resumed.insert(args.id);
    let receipt = control.terminals.restore(&current);
    if let Some(claim) = &declared {
        let failed = receipt
            .as_ref()
            .err()
            .map(|error| format!("the resume may have started it ({error:#})"));
        let _ = vendetta_agents::agents::bindings::settle_resume(claim, failed);
    }
    let receipt = receipt?;
    let process_key = receipt.process.as_ref().map(|root| {
        process_key(
            vendetta_ui_common::process::boot_id(),
            &current.provider,
            root.pid,
            &root.start,
        )
    });
    Ok(serde_json::to_value(Resumed {
        target: receipt.target,
        server_key: receipt.server_key,
        launch_token: receipt.launch_token,
        process_key,
        next: "Call list_agents after startup".into(),
        ..Resumed::default()
    })?)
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
        args.request
            .as_deref()
            .is_none_or(vendetta_protocol::rpc::conversation::SendMessage::is_request),
        "request is 1 to 64 letters, digits, - or _"
    );
    let images = decoded(&args.images)?;
    let pane = args.server_key.as_deref().zip(args.pane.as_deref());
    let delivered = control.deliver_first(
        &args.agent,
        pane,
        &super::handoff::First {
            text: args.prompt.as_deref().unwrap_or_default(),
            images: &images,
            request: args.request.as_deref(),
        },
        args.brief,
        Duration::from_millis(args.wait_ms),
    );
    Ok(serde_json::to_value(delivered)?)
}

#[cfg(test)]
mod tests {
    use vendetta_harness::{
        rpc::Request,
        wire::{ImportRequest, RegisterRequest, ReloadRequest},
    };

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

    #[test]
    fn headless_precedence_and_guards() {
        use super::resolve_headless;
        use vendetta_protocol::rpc::launch::Placement;

        // Precedence: call > role > team > computer.
        // Computer default wins when nothing else speaks.
        assert!(
            resolve_headless("claude", None, false, false, false, true, None, None, true).unwrap()
        );
        // Team overrides computer default.
        assert!(
            !resolve_headless(
                "claude",
                None,
                false,
                false,
                false,
                true,
                None,
                Some(false),
                true
            )
            .unwrap()
        );
        assert!(
            resolve_headless(
                "claude",
                None,
                false,
                false,
                false,
                true,
                None,
                Some(true),
                false
            )
            .unwrap()
        );
        // Role overrides team and computer.
        assert!(
            !resolve_headless(
                "claude",
                None,
                false,
                false,
                false,
                true,
                Some(false),
                Some(true),
                true
            )
            .unwrap()
        );
        // Explicit call (--regular / --headless) always wins.
        assert!(
            !resolve_headless(
                "claude",
                Some(Placement::Tmux),
                false,
                false,
                false,
                true,
                Some(true),
                Some(true),
                true
            )
            .unwrap()
        );
        assert!(
            resolve_headless(
                "claude",
                Some(Placement::Headless),
                false,
                false,
                false,
                true,
                Some(false),
                Some(false),
                false
            )
            .unwrap()
        );

        // Master stays regular on defaults, and refuses explicit headless.
        assert!(
            !resolve_headless(
                "claude",
                None,
                false,
                true,
                false,
                true,
                Some(true),
                Some(true),
                true
            )
            .unwrap()
        );
        let err = resolve_headless(
            "claude",
            Some(Placement::Headless),
            false,
            true,
            false,
            true,
            None,
            None,
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("Master runs in a terminal"), "{err}");

        // Sandbox falls back to regular on defaults, and refuses explicit headless.
        assert!(
            !resolve_headless(
                "claude",
                None,
                false,
                false,
                true,
                true,
                Some(true),
                Some(true),
                true
            )
            .unwrap()
        );
        let err = resolve_headless(
            "claude",
            Some(Placement::Headless),
            false,
            false,
            true,
            true,
            None,
            None,
            false,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("sandbox_unsupported"), "{err}");

        // Non-headless harness falls back to regular on team/role defaults, refuses explicit.
        assert!(
            !resolve_headless(
                "codex",
                None,
                false,
                false,
                false,
                false,
                Some(true),
                Some(true),
                false
            )
            .unwrap()
        );
        assert!(
            resolve_headless(
                "codex",
                Some(Placement::Headless),
                false,
                false,
                false,
                false,
                None,
                None,
                false
            )
            .is_err()
        );
    }
}
