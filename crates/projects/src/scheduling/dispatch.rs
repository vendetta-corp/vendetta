//! Scheduled dispatch keeps durable provider conversations separate from tmux placement.
//! A live exact match always stays in place. Launch/submit errors are deliberately
//! propagated: the durable scheduler must retain its claim and never replay them.

use crate::projects::handle::Handle;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use vendetta_agents::agents::handle::Open;
use vendetta_agents::terminals::terminal::{
    LaunchDestination, LaunchReceipt, Terminal, TerminalRef,
};
use vendetta_protocol::InputBlockReason;
use vendetta_protocol::rpc::conversation::{Origin, OriginKind, SendMessage};
use vendetta_scheduler::{DispatchUncertain, Placement, Schedule, uncertain, validate_prompt};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a launched agent has to appear and take input;
/// `VENDETTA_TEST_SCHEDULE_STARTUP_MS` in a test.
fn startup_timeout() -> Duration {
    vendetta_protocol::deadline("SCHEDULE_STARTUP", STARTUP_TIMEOUT)
}
/// How long a guard's answer may take: its method's own deadline is shorter.
const GUARD_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a run waits for its project's checkout to be cloned, below the
/// scheduler's heartbeat with a sandbox launch after it; a clone still
/// going then leaves the run to a later one.
const CLONE_WAIT: Duration = Duration::from_secs(240);

/// How long a run waits for a worker that is away, as one restarting is, and for the agent in its
/// listing; `VENDETTA_TEST_SCHEDULE_WORKER_WAIT_MS` in a test.
fn worker_wait() -> Duration {
    vendetta_protocol::deadline("SCHEDULE_WORKER_WAIT", Duration::from_secs(120))
}
/// How long the worker may take over one call of a run.
const WORKER_CALL: Duration = Duration::from_secs(60);
/// How long until the worker is asked again.
const WORKER_AGAIN: Duration = Duration::from_millis(200);

fn receipt(schedule: &Schedule, agent: &Value, action: &str) -> Result<Value> {
    Ok(json!({
        "completed": false, "action": action,
        "provider": field(agent, "provider")?, "session_id": field(agent, "session_id")?,
        "server_key": field(agent, "server_key")?,
        "conversation_key": agent["conversation_key"], "pane": field(agent, "pane")?,
        "session_file": agent["session_file"],
        "window": field(agent, "window")?, "tmux_session": field(agent, "project")?,
        "target": format!("{}:{}.{}", field(agent, "tmux_session_id")?,
            field(agent, "window")?, field(agent, "pane")?),
        "requested_tmux_session": schedule.tmux_session,
        "placement": if action == "live" { "existing_live_agent" } else { "managed" },
    }))
}

fn agents(control: &mut dyn Handle) -> Result<Vec<Value>> {
    let mut value = control.schedule_agents()?;
    serde_json::from_value(value["agents"].take()).context("Invalid scheduling agent discovery")
}

fn exact_match<'a>(
    agents: &'a [Value],
    provider: &str,
    session: &str,
) -> Result<Option<&'a Value>> {
    let mut found = None;
    let mut seen = HashSet::new();
    for agent in agents.iter().filter(|agent| {
        agent["provider"].as_str() == Some(provider)
            && agent["session_id"].as_str() == Some(session)
    }) {
        let key = (field(agent, "process_key")?, field(agent, "pane")?);
        if !seen.insert(key) {
            continue;
        }
        ensure!(
            found.is_none(),
            "Multiple live agents match provider {provider} and exact session {session}; refusing ambiguous dispatch"
        );
        found = Some(agent);
    }
    Ok(found)
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|value| !value.is_empty())
        .with_context(|| format!("Agent discovery lacks {key}"))
}

/// The project that holds the Master, or empty with none.
fn master_of(config: &vendetta_base::config::Config) -> &'static str {
    if config.master.on() {
        vendetta_protocol::CHATS
    } else {
        ""
    }
}

/// The configured Master's live agent in `agents`: one process and pane,
/// with its durable conversation, or none; never a guess among several.
pub(super) fn unique_master<'a>(agents: &'a [Value], project: &str) -> Result<Option<&'a Value>> {
    ensure!(
        !project.is_empty(),
        "There is no Master here: [master.start] is not set"
    );
    let mut found: Option<&Value> = None;
    for agent in agents
        .iter()
        .filter(|agent| agent["project"].as_str() == Some(project) && agent["master"] == true)
    {
        ensure!(
            ["process_key", "pane"]
                .iter()
                .all(|key| agent[*key].as_str().is_some_and(|s| !s.is_empty())),
            "Master lacks exact process/pane identity"
        );
        if let Some(previous) = found {
            if previous["process_key"] == agent["process_key"]
                && previous["pane"] == agent["pane"]
                && previous["session_id"] == agent["session_id"]
                && previous["provider"] == agent["provider"]
            {
                continue;
            }
            bail!("Multiple configured master agents; refusing an ambiguous Master schedule");
        }
        ensure!(
            agent["session_id"].as_str().is_some_and(|s| !s.is_empty()),
            "Master lacks durable conversation identity"
        );
        found = Some(agent);
    }
    Ok(found)
}

/// A Master schedule as its resume needs it: the conversation's exact
/// transcript, and the cwd its header records.
fn master_resume(schedule: &Schedule) -> Result<Schedule> {
    let session_id = schedule
        .session_id
        .as_deref()
        .context("A Master schedule names the Master's conversation")?;
    let Some(kind) = vendetta_base::harnesses::id_of(&schedule.provider)
        .filter(|p| vendetta_agents::agents::harness::capabilities(p).transcripts)
    else {
        return Ok(schedule.clone());
    };
    let vendetta_harness::wire::Located { path, cwd } =
        vendetta_agents::agents::harness::sessions::locate(
            kind,
            session_id,
            schedule.session_file.as_deref().map(Path::new),
        )?
        .context(
            "Exact master transcript is not available; refusing an unresumable Master schedule",
        )?;
    let mut resolved = schedule.clone();
    resolved.session_file = Some(
        path.to_str()
            .context("Non-UTF8 master transcript")?
            .to_owned(),
    );
    resolved.cwd = cwd;
    Ok(resolved)
}

/// Whether a plugin's schedule may run now: a Master schedule only for the
/// configured Master's project, and a guard's answer from the schedule's own
/// plugin, asked through the worker.
fn guard(schedule: &Schedule) -> Result<bool> {
    if schedule.master {
        let config = vendetta_base::config::load_current()?;
        if !config.master.on()
            || schedule.tmux_session != vendetta_protocol::CHATS
            || !vendetta_protocol_rt::is_master_directory(&schedule.cwd)
        {
            return Ok(false);
        }
    }
    let Some(guard) = &schedule.guard else {
        return Ok(true);
    };
    let plugin = schedule
        .plugin
        .as_deref()
        .context("Only a plugin's schedule has a guard")?;
    let client =
        vendetta_protocol_rt::Client::connect(&vendetta_protocol_rt::socket_path()?, "schedule")
            .context(
                "A guarded schedule asks its plugin through the worker, which is not running",
            )?;
    let served = client.call("services", json!({}))?;
    ensure!(
        served["services"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|service| service["name"] == guard.service.as_str() && service["plugin"] == plugin),
        "The {plugin} plugin does not serve {}; refusing an unguarded run",
        guard.service
    );
    let answer = client.call_timeout(
        "service_call",
        json!({"service": guard.service, "method": guard.method,
            "args": if guard.args.is_null() { json!({}) } else { guard.args.clone() }}),
        GUARD_TIMEOUT,
    )?;
    answer["eligible"]
        .as_bool()
        .context("A schedule's guard answers {eligible}")
}

fn launch_master(
    host: &Arc<vendetta_agents::terminals::terminal::Terminals>,
    schedule: &Schedule,
    saved: &Path,
) -> Result<LaunchReceipt> {
    let config = vendetta_base::config::load_current()?;
    let settings = config.master.start.as_ref()
        .context("A Master schedule's resume requires a configured master.start to preserve the master profile")?;
    ensure!(
        vendetta_agents::agents::harness::capabilities(&schedule.provider).resumes_from_file,
        "Managed master resume requires a harness that resumes exactly from its transcript file"
    );
    ensure!(
        vendetta_protocol_rt::is_master_directory(&schedule.cwd),
        "A Master schedule resumes only in the Master's folder"
    );
    let (_, sessions) = host.sessions()?;
    let destination = sessions
        .iter()
        .find(|session| session.name == schedule.tmux_session)
        .map_or(
            LaunchDestination::New {
                name: &schedule.tmux_session,
            },
            |session| LaunchDestination::Existing {
                server: &session.server,
                session_id: &session.id,
            },
        );
    let command = vendetta_agents::agents::master_start::command(
        settings,
        Path::new(&schedule.cwd),
        Some(saved),
    )?;
    let command: Vec<&str> = command.iter().map(String::as_str).collect();
    host.launch_command(&schedule.cwd, destination, &command)
}
/// What a run submits: a plugin's run is marked, so its plugin can tell the
/// turn it starts (docs/protocol.md, "Plugin schedules").
fn submitted_text(schedule: &Schedule) -> String {
    match schedule.plugin {
        Some(_) => vendetta_protocol::schedule_run::mark(&schedule.id, &schedule.prompt),
        None => schedule.prompt.clone(),
    }
}

/// The run's prompt to `agent`, which this process listed, through the worker.
fn submit(
    control: &mut dyn Handle,
    schedule: &Schedule,
    agent: &Value,
    mode: &str,
) -> Result<Value> {
    if schedule.master {
        let config = vendetta_base::config::load_current()?;
        let current = agents(control)?;
        let master = unique_master(&current, master_of(&config))?
            .context("Configured master disappeared before submission")?;
        ensure!(
            master["process_key"] == agent["process_key"]
                && master["pane"] == agent["pane"]
                && master["session_id"].as_str() == schedule.session_id.as_deref(),
            "Configured master changed before submission"
        );
    }
    if !guard(schedule)? {
        return Ok(json!({"submitted":false,"suppressed":true,"completed":false}));
    }
    let mut result = receipt(schedule, agent, mode)?;
    let same = |listed: &Value| {
        ["process_key", "pane", "session_id"]
            .iter()
            .all(|key| listed[*key] == agent[*key])
    };
    hand_over(schedule, &submitted_text(schedule), &result, same)?;
    result["submitted"] = json!(true);
    Ok(result)
}

/// Why the worker did not say that it took a prompt.
enum Untaken {
    /// It was not handed over, and may be yet.
    NotYet(anyhow::Error),
    /// The worker refused it: its agent never gets it.
    Refused(anyhow::Error),
    /// It was handed over, and no answer says what became of it. With `again`, the worker knows
    /// it by its id, and can be asked.
    Lost { error: anyhow::Error, again: bool },
}

/// Hands the run's prompt to the worker, which alone saves messages and gives them in order, for
/// the agent `ours` picks from its listing: its `send_message`'s answer once it took the prompt,
/// also as one that waits for its agent. A worker that is away is waited for, and a lost answer
/// asked for again under the same id, which sends nothing twice; one that stays lost is uncertain.
fn hand_over(
    schedule: &Schedule,
    text: &str,
    receipt: &Value,
    ours: impl Fn(&Value) -> bool,
) -> Result<Value> {
    let request = vendetta_protocol_rt::process::uuid()?;
    let mut deadline = Instant::now() + worker_wait();
    let mut lost = None;
    loop {
        match offer(schedule, text, &request, lost.is_some(), &ours) {
            Ok(sent) => return Ok(sent),
            Err(Untaken::Refused(error)) => return Err(error),
            Err(Untaken::NotYet(error)) if Instant::now() >= deadline => {
                return Err(match lost {
                    Some(lost) => uncertain(lost, receipt.clone()),
                    None => error,
                });
            }
            Err(Untaken::NotYet(_)) => {}
            Err(Untaken::Lost { error, again }) => {
                if !again || lost.is_some() && Instant::now() >= deadline {
                    return Err(uncertain(error, receipt.clone()));
                }
                if lost.is_none() {
                    deadline = Instant::now() + worker_wait();
                }
                lost = Some(error);
            }
        }
        thread::sleep(WORKER_AGAIN);
    }
}

/// One try of [`hand_over`], over a connection of its own: a listing's ids are its connection's.
/// `asked` says that an earlier one may have arrived.
fn offer(
    schedule: &Schedule,
    text: &str,
    request: &str,
    asked: bool,
    ours: &impl Fn(&Value) -> bool,
) -> Result<Value, Untaken> {
    let client = worker_client().map_err(Untaken::NotYet)?;
    let listed = client
        .call_timeout("list_agents", json!({}), WORKER_CALL)
        .map_err(Untaken::NotYet)?;
    let agent = listed["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|agent| ours(agent))
        .ok_or_else(|| {
            Untaken::NotYet(anyhow::anyhow!("The worker does not list the run's agent"))
        })?;
    // Only a message the worker saves is known by its id when it comes again.
    let saves = agent["saves_messages"] == true;
    if asked && !saves {
        let error = anyhow::anyhow!("The worker does not save the agent's messages now");
        return Err(Untaken::NotYet(error));
    }
    // The turn a quiet schedule's prompt is about to start is marked; a worker that cannot
    // mark it leaves the reply loud, never the prompt unsent.
    let quiet = schedule.source.as_ref().is_some_and(|source| source.quiet);
    let mark = |on: bool| {
        client.call_timeout(
            "quiet_schedule",
            json!({"agent": agent["conversation_key"], "schedule": schedule.id, "on": on}),
            WORKER_CALL,
        )
    };
    let marked = quiet && agent["state"] != "running" && mark(true).is_ok();
    let message = SendMessage {
        id: field(agent, "id").map_err(Untaken::NotYet)?.to_owned(),
        text: text.to_owned(),
        require_idle: false,
        origin: Some(Origin::of(OriginKind::Schedule, Some(schedule.id.clone()))),
        request: saves.then(|| request.to_owned()),
        ..Default::default()
    };
    let sent = serde_json::to_value(message)
        .map_err(anyhow::Error::from)
        .and_then(|message| client.call_timeout("send_message", message, WORKER_CALL));
    match sent {
        Ok(sent) if sent["submitted"] == true => Ok(sent),
        Ok(sent) => {
            if marked {
                let _ = mark(false);
            }
            let error = anyhow::anyhow!("Scheduled prompt was not submitted: {sent}");
            Err(Untaken::Refused(error))
        }
        Err(error) if !may_have_arrived(&error) => Err(Untaken::NotYet(error)),
        Err(error) => Err(Untaken::Lost {
            error,
            again: saves,
        }),
    }
}

/// Whether a `send_message` that failed with `error` may have reached the agent: not one never
/// written to the worker, nor one a worker that only just started did not take up.
fn may_have_arrived(error: &anyhow::Error) -> bool {
    match error.downcast_ref::<vendetta_protocol_rt::Answered>() {
        Some(answer) => !answer.0.starts_with(vendetta_protocol::WORKER_STARTING),
        None => vendetta_protocol_rt::uncertain(error),
    }
}

/// Waits for the worker, which every run goes through, until it answers and lists every agent:
/// one restarting just as a run is due would else fail it, or hide the agent it is for.
pub(super) fn await_worker() -> Result<()> {
    let deadline = Instant::now() + worker_wait();
    loop {
        let listed = worker_client()
            .and_then(|client| client.call_timeout("list_agents", json!({}), WORKER_CALL));
        let late = Instant::now() >= deadline;
        match listed {
            Ok(listed) if late || listed["partial"] != true => return Ok(()),
            Err(error) if late => return Err(error),
            _ => thread::sleep(WORKER_AGAIN),
        }
    }
}

fn saved_session(schedule: &Schedule) -> Result<Option<std::path::PathBuf>> {
    let Some(id) = &schedule.session_id else {
        return Ok(None);
    };
    let provider = vendetta_base::harnesses::id_of(&schedule.provider)
        .filter(|p| vendetta_agents::agents::harness::capabilities(p).transcripts);
    let Some(provider) = provider else {
        bail!(
            "Cannot safely validate saved {} metadata; only exact live dispatch is supported for existing sessions",
            schedule.provider
        );
    };
    let path = vendetta_agents::agents::harness::resolve_session_file(
        provider,
        id,
        schedule.session_file.as_deref().map(Path::new),
    )?
    .context("The exact saved conversation is unavailable; refusing to create a replacement")?;
    vendetta_agents::agents::harnesses::verify_resume(
        provider,
        id,
        path.to_str().context("Non-UTF8 session file")?,
        &schedule.cwd,
    )?;
    Ok(Some(path))
}

/// Whether an unidentified live process might already be the conversation an
/// existing-mode schedule would resume. A new conversation is found by its own
/// launched pane, so unrelated unidentified agents never block it.
fn may_already_run(schedule: &Schedule, before: &[Value]) -> bool {
    schedule.session_id.is_some()
        && before.iter().any(|agent| {
            agent["provider"].as_str() == Some(schedule.provider.as_str())
                && agent["session_id"].as_str().is_none_or(str::is_empty)
        })
}

/// Why a reusing schedule's conversation is no longer there to resume: the
/// owner deleted it from the history, or its provider no longer has it, where
/// it was (`hint`) or anywhere the provider keeps conversations.
fn gone(provider: &str, session_id: &str, hint: Option<&Path>) -> Result<Option<&'static str>> {
    if vendetta_agents::agents::history::conversation_deleted(provider, session_id)? {
        return Ok(Some("deleted"));
    }
    Ok(
        vendetta_agents::agents::harness::resolve_session_file(provider, session_id, hint)?
            .is_none()
            .then_some("missing"),
    )
}

/// The transcript of a conversation a reusing schedule may take on: one the
/// owner has not deleted, whose transcript is where it was (`hint`) or where
/// its provider keeps them, and which ran in the schedule's folder.
pub fn reusable(
    schedule: &Schedule,
    session_id: &str,
    hint: Option<&Path>,
) -> Result<Option<std::path::PathBuf>> {
    let provider = vendetta_base::harnesses::id_of(&schedule.provider)
        .filter(|provider| vendetta_agents::agents::harness::capabilities(provider).transcripts)
        .with_context(|| format!("Cannot reuse a {} conversation", schedule.provider))?;
    if vendetta_agents::agents::history::conversation_deleted(provider, session_id)? {
        return Ok(None);
    }
    let hint = hint.filter(|file| file.is_file());
    Ok(
        vendetta_agents::agents::harness::sessions::locate(provider, session_id, hint)?
            .filter(|found| Path::new(&found.cwd) == Path::new(&schedule.cwd))
            .map(|found| found.path),
    )
}

/// A reusing schedule names the conversation it remembers as `session_id`, or
/// none before its first run. One that is live gets the prompt in place, one
/// that exited is resumed, and one that is gone is replaced by a new agent; the
/// receipt says which it replaced as `replaced: {session_id, reason}`.
pub fn dispatch(
    host: &Arc<vendetta_agents::terminals::terminal::Terminals>,
    schedule: &Schedule,
) -> Result<Value> {
    let schedule = &renamed(schedule);
    vendetta_agents::agents::harnesses::reread();
    // A harness its plugin declared since this scheduler started, as on a
    // sandbox's first start, is known to the run; any other says so below.
    let _ = vendetta_agents::agents::harness_link::while_starting(&schedule.provider, || {
        vendetta_base::harnesses::id_of(&schedule.provider)
            .map(|_| ())
            .context("unknown harness")
    });
    if let Some(placement) = &schedule.placement {
        return dispatch_placed(host, schedule, placement);
    }
    if let Some(source) = &schedule.source
        && let Some(agent) = &source.agent
    {
        if let Some(sandbox) = sandbox_project(schedule) {
            return dispatch_declared_sandbox(&sandbox, schedule, &source.folder, agent);
        }
        return dispatch_declared(host, schedule, &source.folder, agent);
    }
    if let Some(sandbox) = sandbox_project(schedule) {
        return dispatch_sandbox(&sandbox, schedule);
    }
    let (Some(id), true) = (&schedule.session_id, schedule.reuse) else {
        return dispatch_target(host, schedule);
    };
    let provider = vendetta_base::harnesses::id_of(&schedule.provider)
        .filter(|provider| vendetta_agents::agents::harness::capabilities(provider).transcripts)
        .with_context(|| format!("Cannot reuse a {} conversation", schedule.provider))?;
    // A transcript that moved is looked for where the provider keeps them.
    let mut target = schedule.clone();
    if target
        .session_file
        .as_deref()
        .is_some_and(|file| !Path::new(file).is_file())
    {
        target.session_file = None;
    }
    let live = exact_match(
        &agents(&mut *crate::projects::handle::open(
            host.clone(),
            Open::default(),
        ))?,
        &schedule.provider,
        id,
    )?
    .is_some();
    let reason = if live {
        None
    } else {
        gone(provider, id, target.session_file.as_deref().map(Path::new))?
    };
    let Some(reason) = reason else {
        return dispatch_target(host, &target);
    };
    let replaced = json!({"session_id": id, "reason": reason});
    let mut fresh = target;
    fresh.session_id = None;
    fresh.session_file = None;
    match dispatch_target(host, &fresh) {
        Ok(mut receipt) => {
            receipt["replaced"] = replaced;
            Ok(receipt)
        }
        Err(error) => match error.downcast::<DispatchUncertain>() {
            Ok(mut uncertain) => {
                uncertain.receipt["replaced"] = replaced;
                Err(uncertain.into())
            }
            Err(error) => Err(error),
        },
    }
}

/// A schedule naming a project: placed as `create_agent` places a launch by
/// record, then run in the checkout it found, here or in its sandbox. With
/// none there yet, the run clones one first, as a job, and waits for it.
fn dispatch_placed(
    host: &Arc<vendetta_agents::terminals::terminal::Terminals>,
    schedule: &Schedule,
    placement: &Placement,
) -> Result<Value> {
    ensure!(
        !schedule.master && schedule.guard.is_none() && schedule.source.is_none(),
        "A project schedule is the owner's own"
    );
    validate_prompt(&schedule.prompt)?;
    let client = worker_client()?;
    let mut ask = json!({"provider": schedule.provider, "project_id": placement.project_id});
    if let Some(place) = &placement.place {
        ask["place"] = json!(place);
    }
    if let Some(subdir) = &placement.subdir {
        ask["subdir"] = json!(subdir);
    }
    if let Some(on_host) = &placement.on_host {
        ask["host"] = json!(on_host);
    }
    let check = || {
        let mut ask = ask.clone();
        ask["check_only"] = json!(true);
        client.call_timeout("create_agent", ask, Duration::from_secs(30))
    };
    let mut checked = check()?;
    if checked.get("clone").is_some() || cloning(&client, &placement.project_id)?.is_some() {
        let job =
            match cloning(&client, &placement.project_id)? {
                Some(job) => job,
                None => client.call_timeout(
                    "create_agent",
                    ask.clone(),
                    Duration::from_secs(60),
                )?["job"]["id"]
                    .as_str()
                    .context("The clone started no job")?
                    .to_owned(),
            };
        let deadline = Instant::now() + CLONE_WAIT;
        let ended = loop {
            if let Some(found) = client.call("jobs", json!({}))?["jobs"]
                .as_array()
                .and_then(|jobs| jobs.iter().find(|found| found["id"] == job.as_str()))
                .filter(|found| found["state"] != "running")
            {
                break found.clone();
            }
            ensure!(
                Instant::now() < deadline,
                "project_cloning: job {job} is still making its checkout; a later run starts there"
            );
            thread::sleep(Duration::from_secs(1));
        };
        ensure!(
            ended["state"] == "done",
            "The clone for this run failed: {}",
            ended["error"].as_str().unwrap_or("no reason given")
        );
        checked = check()?;
    }
    if let Some(refused) = checked["refused"].as_str() {
        bail!("{refused}");
    }
    let (Some(place), Some(cwd), Some(project)) = (
        checked["place"].as_str(),
        checked["cwd"].as_str(),
        checked["project"].as_str(),
    ) else {
        bail!(
            "project_no_checkout: {} has no checkout to run in",
            placement.project_id
        );
    };
    let mut resolved = schedule.clone();
    resolved.placement = None;
    resolved.cwd = cwd.to_owned();
    resolved.tmux_session = project.to_owned();
    if place == vendetta_protocol::rpc::projects::HOST {
        dispatch(host, &resolved)
    } else {
        dispatch_sandbox(place, &resolved)
    }
}

/// The running job making this project's checkout, if one is.
fn cloning(client: &vendetta_protocol_rt::Client, id: &str) -> Result<Option<String>> {
    let projects = client.call("list_projects", json!({}))?;
    let Some(name) = projects["projects"]
        .as_array()
        .and_then(|all| all.iter().find(|project| project["id"] == id))
        .and_then(|project| project["name"].as_str())
    else {
        return Ok(None);
    };
    let sandbox = vendetta_protocol::sandbox_name(name).unwrap_or_default();
    Ok(client.call("jobs", json!({}))?["jobs"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|job| {
            job["state"] == "running"
                && matches!(
                    job["kind"].as_str(),
                    Some("project_clone" | "project_create")
                )
                && (job["target"] == name || job["target"] == sandbox.as_str())
        })
        .and_then(|job| job["id"].as_str().map(str::to_owned)))
}

/// A project file schedule's run for a declared agent: a prompt to its
/// conversation while it runs, else a certain failure. It never launches:
/// starting declared agents is the worker's.
fn dispatch_declared(
    host: &Arc<vendetta_agents::terminals::terminal::Terminals>,
    schedule: &Schedule,
    folder: &str,
    id: &str,
) -> Result<Value> {
    let declared = declared_agent(schedule, folder, id)?;
    let session = declared
        .session_id
        .as_deref()
        .filter(|_| declared.provider == schedule.provider)
        .with_context(|| format!("declared_not_running: {id} has no conversation yet"))?;
    let mut control = crate::projects::handle::open(host.clone(), Open::default());
    let listed = agents(&mut *control)?;
    let found = exact_match(&listed, &schedule.provider, session)?;
    if found.is_none() && declared.idle_stopped && !declared.paused && declared.failed.is_none() {
        return wake_declared(&mut *control, schedule, &declared, session, &listed);
    }
    let agent = found.with_context(|| not_running(&declared))?;
    submit(&mut *control, schedule, agent, "live")
}

/// Declared agent `id` of `folder`, once the schedule's prompt is checked.
fn declared_agent(
    schedule: &Schedule,
    folder: &str,
    id: &str,
) -> Result<vendetta_agents::agents::bindings::Declared> {
    validate_prompt(&schedule.prompt)?;
    vendetta_agents::agents::bindings::store()?
        .agents
        .into_iter()
        .find(|agent| agent.folder == folder && agent.id == id && agent.active())
        .with_context(|| format!("declared_not_running: {id} has not started yet"))
}

/// Why a declared agent's run found nothing running it.
fn not_running(declared: &vendetta_agents::agents::bindings::Declared) -> String {
    format!(
        "declared_not_running: {} is {}",
        declared.id,
        if declared.paused {
            "paused"
        } else if declared.failed.is_some() {
            "failed"
        } else {
            "not running"
        }
    )
}

/// A declared agent stopped while idle: its conversation resumed, as anyone
/// who prompts it resumes it, and the run's prompt sent once it takes input.
fn wake_declared(
    control: &mut dyn Handle,
    schedule: &Schedule,
    declared: &vendetta_agents::agents::bindings::Declared,
    session: &str,
    before: &[Value],
) -> Result<Value> {
    let key = declared
        .conversation_key()
        .with_context(|| {
            format!(
                "declared_not_running: {} has no conversation yet",
                declared.id
            )
        })?
        .to_owned();
    let history = control.call(
        "list_history",
        json!({"conversation_key": key, "limit": 50}),
    )?;
    let entry = history["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| {
            entry["exited"] == true
                && entry["resumed"] != true
                && entry["session_id"] == session
                && entry["provider"] == schedule.provider.as_str()
        })
        .with_context(|| {
            format!(
                "declared_not_running: {} is stopped while idle, and its conversation was not found to resume",
                declared.id
            )
        })?
        .clone();
    let mut startup_receipt = json!({
        "provider": schedule.provider, "expected_session_id": session,
        "requested_tmux_session": schedule.tmux_session, "action": "resumed",
    });
    let resumed = control.call("resume_agent", json!({"id": entry["id"]}))?;
    let location = TerminalRef::new(
        field(&resumed, "server_key")?.to_owned(),
        field(&resumed, "target")?.to_owned(),
    );
    startup_receipt["target"] = json!(location.target);
    startup_receipt["server_key"] = json!(location.server);
    let mut resuming = schedule.clone();
    resuming.session_id = Some(session.to_owned());
    await_startup(control, &resuming, before, &location, &mut startup_receipt)
        .map_err(|error| uncertain(error, startup_receipt))
}

/// `schedule` with the folder and transcript it was made with read as
/// where sandboxes' rename moved them.
fn renamed(schedule: &Schedule) -> Schedule {
    let mut schedule = schedule.clone();
    schedule.cwd = vendetta_harness::renamed(&schedule.cwd);
    schedule.session_file = schedule
        .session_file
        .as_deref()
        .map(vendetta_harness::renamed);
    schedule
}

/// The sandbox a schedule's project runs in, if it is a sandbox project.
fn sandbox_project(schedule: &Schedule) -> Option<String> {
    let settings = vendetta_people::people::sandboxes::settings(
        vendetta_base::config::running().map(ToOwned::to_owned),
    )
    .ok()?;
    let state = vendetta_protocol_rt::state_directory();
    vendetta_people::people::sandboxes::configured(&settings, &state)
        .into_iter()
        .find(|sandbox| {
            sandbox.name == schedule.tmux_session
                || Path::new(&schedule.cwd).starts_with(&sandbox.clone)
                || Path::new(&schedule.cwd) == sandbox.repo
        })
        .map(|sandbox| sandbox.name)
}

/// A sandbox's agents as the worker lists them.
fn sandbox_agents(client: &vendetta_protocol_rt::Client, sandbox: &str) -> Result<Vec<Value>> {
    Ok(client.call("list_agents", json!({}))?["agents"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|agent| agent["sandbox"]["name"] == sandbox)
        .collect())
}

fn worker_client() -> Result<vendetta_protocol_rt::Client> {
    vendetta_protocol_rt::Client::connect(&vendetta_protocol_rt::socket_path()?, "schedule")
        .context("A schedule runs through the worker, which is not running")
}

/// Sends the schedule's prompt to a sandbox's agent the worker listed.
fn send_in_sandbox(schedule: &Schedule, agent: &Value, mut receipt: Value) -> Result<Value> {
    receipt["process_key"] = agent["process_key"].clone();
    receipt["conversation_key"] = agent["conversation_key"].clone();
    let same = |listed: &Value| listed["process_key"] == agent["process_key"];
    let sent = hand_over(schedule, &schedule.prompt, &receipt, same)?;
    receipt["submitted"] = json!(true);
    receipt["send"] = sent;
    Ok(receipt)
}

/// A run in a sandbox project, through the worker, which holds the links: a
/// new agent in the sandbox, or for a reusing schedule the conversation it
/// remembers there, prompted in place, resumed once exited, and replaced only
/// once the sandbox no longer has it.
fn dispatch_sandbox(sandbox: &str, schedule: &Schedule) -> Result<Value> {
    validate_prompt(&schedule.prompt)?;
    ensure!(
        (schedule.session_id.is_none() || schedule.reuse)
            && !schedule.master
            && schedule.guard.is_none(),
        "sandbox_unsupported: a sandbox project's schedule starts a new agent or reuses its own conversation"
    );
    let client = worker_client()?;
    let mut replaced = None;
    if schedule.reuse
        && let Some(session) = &schedule.session_id
    {
        match reuse_in_sandbox(&client, sandbox, schedule, session)? {
            Some(receipt) => return Ok(receipt),
            None => replaced = Some(json!({"session_id": session, "reason": "deleted"})),
        }
    }
    new_in_sandbox(&client, sandbox, schedule, replaced)
}

/// A reusing run in a sandbox: `None` when its conversation is no longer
/// there, live or in its history.
fn reuse_in_sandbox(
    client: &vendetta_protocol_rt::Client,
    sandbox: &str,
    schedule: &Schedule,
    session: &str,
) -> Result<Option<Value>> {
    let key = vendetta_protocol::sandbox_key(
        sandbox,
        &vendetta_protocol::conversation_key("", &schedule.provider, 0, "", session),
    )
    .context("Not a conversation of this sandbox")?;
    let ours = |agent: &Value| agent["conversation_key"] == key.as_str();
    let mut receipt = json!({"provider": schedule.provider, "action": "reuse",
        "requested_tmux_session": schedule.tmux_session, "sandbox": sandbox,
        "session_id": session});
    if let Some(agent) = sandbox_agents(client, sandbox)?.into_iter().find(ours) {
        receipt["mode"] = json!("live");
        return send_in_sandbox(schedule, &agent, receipt).map(Some);
    }
    let history = client.call("list_history", json!({"limit": 2000}))?;
    let Some(entry) = history["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| ours(entry))
        .cloned()
    else {
        return Ok(None);
    };
    receipt["mode"] = json!("resumed");
    // A refusal is certain; an ended connection may have resumed it.
    client
        .call_timeout(
            "resume_agent",
            json!({"id": entry["id"]}),
            Duration::from_secs(240),
        )
        .map_err(|error| {
            if vendetta_protocol_rt::uncertain(&error) {
                uncertain(error, receipt.clone())
            } else {
                error
            }
        })?;
    let deadline = Instant::now() + startup_timeout();
    let agent = loop {
        let listed =
            sandbox_agents(client, sandbox).map_err(|error| uncertain(error, receipt.clone()))?;
        if let Some(agent) = listed
            .into_iter()
            .find(|agent| ours(agent) && agent["state"] == "idle")
        {
            break agent;
        }
        if Instant::now() > deadline {
            return Err(uncertain(
                anyhow::anyhow!("The sandbox's resumed agent did not take input in time"),
                receipt,
            ));
        }
        thread::sleep(Duration::from_millis(250));
    };
    send_in_sandbox(schedule, &agent, receipt.clone())
        .map(Some)
        .map_err(|error| uncertain(error, receipt))
}

/// A new agent in the sandbox, then the prompt once it takes input. A
/// reusing schedule remembers its conversation from the receipt.
fn new_in_sandbox(
    client: &vendetta_protocol_rt::Client,
    sandbox: &str,
    schedule: &Schedule,
    replaced: Option<Value>,
) -> Result<Value> {
    let before: HashSet<String> = sandbox_agents(client, sandbox)?
        .iter()
        .filter_map(|agent| agent["process_key"].as_str().map(str::to_owned))
        .collect();
    let mut receipt = json!({"provider": schedule.provider, "action": "new",
        "requested_tmux_session": schedule.tmux_session, "sandbox": sandbox});
    if let Some(replaced) = replaced {
        receipt["replaced"] = replaced;
    }
    // A refusal is certain; an ended connection may have started the run,
    // which is never replayed.
    let created = client
        .call_timeout(
            "create_agent",
            json!({"project": sandbox, "provider": schedule.provider, "cwd": schedule.cwd}),
            Duration::from_secs(240),
        )
        .map_err(|error| {
            if vendetta_protocol_rt::uncertain(&error) {
                uncertain(error, receipt.clone())
            } else {
                error
            }
        })?;
    receipt["launch"] = created;
    let deadline = Instant::now() + startup_timeout();
    let agent = loop {
        let fresh =
            sandbox_agents(client, sandbox).map_err(|error| uncertain(error, receipt.clone()))?;
        // The agent this run's create_agent started: its pane in the sandbox.
        let started = receipt["launch"]["sandbox"]["pane"]
            .as_str()
            .unwrap_or_default();
        if let Some(agent) = fresh.into_iter().find(|agent| {
            agent["process_key"]
                .as_str()
                .is_some_and(|key| !before.contains(key))
                && !started.is_empty()
                && agent["sandbox"]["pane"] == started
                && agent["state"] == "idle"
        }) {
            break agent;
        }
        if Instant::now() > deadline {
            return Err(uncertain(
                anyhow::anyhow!("The sandbox's new agent did not take input in time"),
                receipt,
            ));
        }
        thread::sleep(Duration::from_millis(250));
    };
    // What a reusing schedule remembers: its conversation, once named.
    if let Some(session) = agent["session_id"].as_str().filter(|id| !id.is_empty()) {
        receipt["session_id"] = json!(session);
    }
    send_in_sandbox(schedule, &agent, receipt.clone()).map_err(|error| uncertain(error, receipt))
}

/// A project file schedule's run for a declared agent of a sandbox: a prompt
/// to its conversation there while it runs, else a certain failure.
fn dispatch_declared_sandbox(
    sandbox: &str,
    schedule: &Schedule,
    folder: &str,
    id: &str,
) -> Result<Value> {
    let declared = declared_agent(schedule, folder, id)?;
    let keys = declared.keys();
    ensure!(
        !keys.is_empty(),
        "declared_not_running: {id} has no conversation yet"
    );
    let client = worker_client()?;
    let agent = sandbox_agents(&client, sandbox)?
        .into_iter()
        .find(|agent| {
            ["conversation_key", "process_key"]
                .iter()
                .any(|field| keys.iter().any(|key| agent[*field] == key.as_str()))
        })
        .with_context(|| not_running(&declared))?;
    let receipt = json!({"provider": schedule.provider, "action": "live", "mode": "live",
        "requested_tmux_session": schedule.tmux_session, "sandbox": sandbox});
    send_in_sandbox(schedule, &agent, receipt)
}

fn dispatch_target(
    host: &Arc<vendetta_agents::terminals::terminal::Terminals>,
    schedule: &Schedule,
) -> Result<Value> {
    if !guard(schedule)? {
        return Ok(json!({"submitted":false,"suppressed":true,"completed":false}));
    }
    validate_prompt(&schedule.prompt)?;
    let Some(provider) = vendetta_base::harnesses::id_of(&schedule.provider) else {
        bail!("Unknown schedule provider: {}", schedule.provider);
    };
    if let Some(id) = &schedule.session_id {
        ensure!(
            vendetta_agents::agents::harness::safe_session_id(id),
            "Existing mode requires a safe, nonempty exact session ID"
        );
    } else {
        ensure!(
            schedule.session_file.is_none(),
            "New mode cannot specify a saved session file"
        );
    }
    let mut control = crate::projects::handle::open(host.clone(), Open::default());
    let before = agents(&mut *control)?;
    if schedule.master {
        let config = vendetta_base::config::load_current()?;
        if let Some(master) = unique_master(&before, master_of(&config))? {
            ensure!(
                master["provider"].as_str() == Some(schedule.provider.as_str())
                    && master["session_id"].as_str() == schedule.session_id.as_deref(),
                "Configured master identity changed; refusing a stale Master schedule"
            );
        }
        ensure!(
            schedule.session_id.is_some(),
            "A Master schedule cannot create a fresh conversation"
        );
    }
    if let Some(id) = &schedule.session_id
        && let Some(agent) = exact_match(&before, &schedule.provider, id)?
    {
        return submit(&mut *control, schedule, agent, "live");
    }
    // A Master resumes its exact transcript, in the cwd its header records.
    let resolved;
    let schedule = if schedule.master {
        resolved = master_resume(schedule)?;
        &resolved
    } else {
        schedule
    };
    ensure!(
        !may_already_run(schedule, &before),
        "A live {} process has no durable session identity yet; refusing a potentially duplicate resume",
        schedule.provider
    );
    ensure!(
        vendetta_agents::agents::harness::capabilities(provider).launchable,
        "Provider {} is supported only for an exact live session, not scheduled startup",
        schedule.provider
    );
    ensure!(
        !schedule.tmux_session.is_empty()
            && !schedule.tmux_session.starts_with('-')
            && !schedule.tmux_session.contains(':')
            && !schedule.tmux_session.chars().any(char::is_control),
        "Invalid scheduled tmux session name"
    );
    ensure!(
        Path::new(&schedule.cwd).is_absolute()
            && Path::new(&schedule.cwd).is_dir()
            && !schedule.cwd.chars().any(char::is_control),
        "Scheduled cwd must be an existing absolute directory: {}",
        schedule.cwd
    );

    // No provider's fuzzy picker, last-session default, or new-session fallback
    // is allowed in existing mode: a harness resumes the exact validated file.
    let saved = saved_session(schedule)?;
    let arguments = match (&saved, schedule.session_id.as_deref()) {
        (Some(file), Some(id)) => vendetta_agents::agents::harnesses::resume(
            provider,
            id,
            file.to_str().context("Non-UTF8 session file")?,
            &schedule.cwd,
        )?,
        (_, None) => Vec::new(),
        _ => bail!("Unsupported scheduled resume provider"),
    };
    let mut startup_receipt = json!({
        "provider": schedule.provider, "expected_session_id": schedule.session_id,
        "requested_tmux_session": schedule.tmux_session,
        "action": if schedule.session_id.is_some() { "resumed" } else { "new" },
    });
    let launch = if schedule.master {
        launch_master(
            host,
            schedule,
            saved.as_deref().context("No exact master session file")?,
        )
    } else {
        host.schedule_launch(
            provider,
            &schedule.cwd,
            &schedule.tmux_session,
            &arguments.iter().map(String::as_str).collect::<Vec<_>>(),
            schedule.session_id.as_deref(),
        )
    }
    .map_err(|error| uncertain(error, startup_receipt.clone()))?;
    // What started it is not worth failing the run.
    let origin = vendetta_agents::agents::launch::Origin {
        agent: None,
        schedule: Some(schedule.id.clone()),
    };
    let _ = vendetta_agents::agents::launch::record_origin(&**host, &launch, &origin);
    startup_receipt["target"] = json!(launch.target);
    startup_receipt["server_key"] = json!(launch.server_key);
    startup_receipt["launch_token"] = json!(launch.launch_token);
    await_startup(
        &mut *control,
        schedule,
        &before,
        &launch.location(),
        &mut startup_receipt,
    )
    .map_err(|error| uncertain(error, startup_receipt))
}

fn await_startup(
    control: &mut dyn Handle,
    schedule: &Schedule,
    before: &[Value],
    location: &TerminalRef,
    startup_receipt: &mut Value,
) -> Result<Value> {
    let pane = location
        .target
        .rsplit_once('.')
        .context("Missing launched pane identity")?
        .1;
    let deadline = Instant::now() + startup_timeout();
    let mut last_reason = String::from("No exact durable conversation was discovered.");
    loop {
        let mut value = control.schedule_agents_launching(Some((&location.server, pane)))?;
        let current: Vec<Value> = serde_json::from_value(value["agents"].take())
            .context("Invalid scheduling agent discovery")?;
        let mut launched = current.iter().filter(|agent| {
            agent["pane"].as_str() == Some(pane)
                && agent["server_key"].as_str() == Some(location.server.as_str())
        });
        if let Some(agent) = launched.next() {
            ensure!(
                launched.next().is_none(),
                "Multiple agents appeared in launched pane {pane}"
            );
            ensure!(
                agent["provider"].as_str() == Some(schedule.provider.as_str()),
                "Unexpected provider in launched pane {pane}"
            );
            let actual_target = format!(
                "{}:{}.{}",
                field(agent, "tmux_session_id")?,
                field(agent, "window")?,
                field(agent, "pane")?
            );
            ensure!(
                actual_target == location.target,
                "Launched tmux placement changed; no prompt sent"
            );
            if let Some(id) = agent["session_id"].as_str().filter(|id| !id.is_empty()) {
                *startup_receipt = receipt(
                    schedule,
                    agent,
                    if schedule.session_id.is_some() {
                        "resumed"
                    } else {
                        "new"
                    },
                )?;
                startup_receipt["expected_session_id"] = json!(schedule.session_id);
                if let Some(expected) = &schedule.session_id {
                    ensure!(
                        id == expected,
                        "Resumed identity mismatch: expected {expected}, observed {id}; no prompt sent"
                    );
                } else {
                    ensure!(
                        !before.iter().any(|old| {
                            old["process_key"] == agent["process_key"]
                                || (old["provider"] == agent["provider"]
                                    && old["session_id"] == agent["session_id"])
                        }),
                        "New agent reused an existing process or conversation; no prompt sent"
                    );
                }
                exact_match(&current, &schedule.provider, id)?
                    .context("Launched conversation disappeared")?;
                let status = match control.call(
                    "read_agent",
                    json!({
                        "id": field(agent, "id")?, "lines": 1, "check_input": true,
                    }),
                ) {
                    Ok(status) => status,
                    // Listed as a wrapper that has since exec'd the provider,
                    // or gone: nothing was sent, so list again.
                    Err(error)
                        if error
                            .downcast_ref::<vendetta_agents::agents::listed::Stale>()
                            .is_some() =>
                    {
                        last_reason = "The launched process changed before it took input.".into();
                        ensure!(
                            Instant::now() < deadline,
                            "Timed out waiting for safe input on launched pane {pane}; no prompt sent. {last_reason}"
                        );
                        thread::sleep(Duration::from_millis(200));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if status["input_ready"] == true {
                    return submit(
                        control,
                        schedule,
                        agent,
                        if schedule.session_id.is_some() {
                            "resumed"
                        } else {
                            "new"
                        },
                    );
                }
                last_reason = blocked_words(&status);
                ensure!(
                    !matches!(
                        status["input_blocked_reason"].as_str(),
                        Some("approval" | "question_pending")
                    ),
                    "Scheduled startup requires human interaction; no prompt sent. {last_reason}"
                );
            }
        }
        ensure!(
            Instant::now() < deadline,
            "Timed out waiting for safe input on launched pane {pane}; no prompt sent. {last_reason}"
        );
        thread::sleep(Duration::from_millis(200));
    }
}

/// Why a launched agent takes no input yet, as a sentence.
fn blocked_words(status: &Value) -> String {
    status["input_blocked_reason"]
        .as_str()
        .map_or("It is not ready.", InputBlockReason::words)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_not_ready_says_why_in_words() {
        assert_eq!(
            blocked_words(&json!({"input_blocked_reason": "not_foreground"})),
            InputBlockReason::NotForeground.message()
        );
        assert_eq!(blocked_words(&json!({})), "It is not ready.");
    }

    /// A plugin's Master schedule for the agent `master` lists, resolved for
    /// its resume.
    fn hub_schedule(master: &Value, project: &str) -> Result<Schedule> {
        master_resume(&Schedule {
            id: "hub-reminder".into(),
            cron: None,
            at: None,
            timezone: None,
            enabled: true,
            provider: master["provider"].as_str().unwrap().into(),
            session_id: master["session_id"].as_str().map(str::to_owned),
            session_file: master["session_file"].as_str().map(str::to_owned),
            reuse: false,
            cwd: master["cwd"].as_str().unwrap_or("/").into(),
            tmux_session: project.into(),
            prompt: "Remind".into(),
            master: true,
            guard: None,
            source: None,
            plugin: Some("hub".into()),
            placement: None,
        })
    }

    #[test]
    fn only_a_plugins_run_is_marked() {
        let mut schedule = Schedule {
            id: "hub-reminder".into(),
            cron: None,
            at: None,
            timezone: None,
            enabled: true,
            provider: "fixture".into(),
            session_id: Some("one".into()),
            session_file: None,
            reuse: false,
            cwd: "/".into(),
            tmux_session: "fixture".into(),
            prompt: "Remind".into(),
            master: true,
            guard: None,
            source: None,
            plugin: Some("hub".into()),
            placement: None,
        };
        assert_eq!(
            submitted_text(&schedule),
            "[vendetta-schedule hub-reminder]\nRemind"
        );
        schedule.plugin = None;
        assert_eq!(submitted_text(&schedule), "Remind");
    }

    #[test]
    fn exact_master_selection_rejects_ambiguity_and_missing_session_identity() {
        let first = json!({"project":"Chats","master":true,"process_key":"p1","pane":"%1","session_id":"one"});
        let second = json!({"project":"Chats","master":true,"process_key":"p2","pane":"%2","session_id":"two"});
        assert!(unique_master(&[first.clone(), second], "Chats").is_err());
        assert!(
            unique_master(&[json!({"project":"Chats","pane":"%3"})], "Chats")
                .unwrap()
                .is_none()
        );
        assert!(
            unique_master(
                &[json!({"project":"Chats","master":true,"session_id":null})],
                "Chats"
            )
            .is_err()
        );
        let duplicate_observation = [first.clone(), first];
        assert_eq!(
            unique_master(&duplicate_observation, "Chats")
                .unwrap()
                .unwrap()["session_id"],
            "one"
        );
    }

    #[test]
    fn existing_schedule_validates_identity_and_metadata_cwd() {
        vendetta_layers_testing::serve();
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let id = "977e0895-9d0d-429f-976b-2241cf573f0a";
        let path = dir.path().join(format!("{id}.jsonl"));
        let header = json!({"type":"session","id":id,"cwd":dir.path()});
        std::fs::write(&path, format!("{header}\n")).unwrap();
        let master = json!({
            "provider":"fixture","session_id":id,"session_file":path,"cwd":"/stale-pane"
        });
        let schedule = hub_schedule(&master, "fixture").unwrap();
        assert_eq!(schedule.cwd, dir.path().to_string_lossy());
        assert_eq!(saved_session(&schedule).unwrap(), Some(path.clone()));
        let mut foreign = header;
        foreign["id"] = json!("11111111-1111-4111-8111-111111111111");
        std::fs::write(&path, format!("{foreign}\n")).unwrap();
        assert!(saved_session(&schedule).is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(saved_session(&schedule).is_err());
    }

    fn agent(provider: &str, session: &str, process: &str, pane: &str) -> Value {
        json!({"provider":provider,"session_id":session,"process_key":process,"pane":pane})
    }

    #[test]
    fn unidentified_agents_block_only_existing_resumes() {
        let mut schedule = Schedule {
            id: "daily".into(),
            cron: Some("0 6 * * *".into()),
            at: None,
            timezone: None,
            enabled: true,
            provider: "claude".into(),
            session_id: None,
            session_file: None,
            reuse: false,
            cwd: "/".into(),
            tmux_session: "dot".into(),
            prompt: "check".into(),
            master: false,
            guard: None,
            source: None,
            plugin: None,
            placement: None,
        };
        let unidentified = [
            agent("claude", "", "p1", "%1"),
            agent("fixture", "x", "p2", "%2"),
        ];
        assert!(!may_already_run(&schedule, &unidentified));
        schedule.session_id = Some("977e0895-9d0d-429f-976b-2241cf573f0a".into());
        assert!(may_already_run(&schedule, &unidentified));
        assert!(!may_already_run(
            &schedule,
            &[agent("claude", "y", "p1", "%1")]
        ));
        schedule.provider = "codex".into();
        assert!(!may_already_run(&schedule, &unidentified));
    }

    #[test]
    fn master_resume_uses_exact_header_cwd_not_live_pane_cwd() {
        vendetta_layers_testing::serve();
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let launch_cwd = directory.path().join("original");
        let pane_cwd = directory.path().join("later-pane-cwd");
        std::fs::create_dir(&launch_cwd).unwrap();
        std::fs::create_dir(&pane_cwd).unwrap();
        let header = json!({"type":"session","id":"owned-master","cwd":launch_cwd});
        let saved = directory.path().join("omp.jsonl");
        std::fs::write(&saved, format!("{header}\n")).unwrap();
        let master = json!({
            "provider":"fixture","session_id":"owned-master","session_file":saved,
            "cwd":pane_cwd,"pane":"%7","process_key":"owned-process",
        });
        let schedule = hub_schedule(&master, "logical-master").unwrap();
        assert_eq!(Path::new(&schedule.cwd), launch_cwd);
        assert_eq!(schedule.session_file.as_deref(), saved.to_str());
        assert_eq!(schedule.tmux_session, "logical-master");
        assert_eq!(
            exact_match(&[master], "fixture", "owned-master")
                .unwrap()
                .unwrap()["pane"],
            "%7"
        );
    }

    #[test]
    fn master_resume_rejects_mismatched_saved_conversation() {
        vendetta_layers_testing::serve();
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let saved = directory.path().join("wrong.jsonl");
        std::fs::write(
            &saved,
            format!(
                "{}\n",
                json!({
                    "type":"session","id":"other-master","cwd":directory.path(),
                })
            ),
        )
        .unwrap();
        let master = json!({
            "provider":"fixture","session_id":"expected-master","session_file":saved,
            "cwd":directory.path(),
        });
        assert!(
            hub_schedule(&master, "logical-master")
                .err()
                .unwrap()
                .to_string()
                .contains("header does not match")
        );
    }

    #[test]
    fn exact_identity_ignores_placement_and_other_providers() {
        let list = vec![
            agent("fixture", "wanted-longer", "a", "%1"),
            agent("codex", "wanted", "b", "%2"),
            agent("fixture", "wanted", "c", "%3"),
        ];
        assert_eq!(
            exact_match(&list, "fixture", "wanted").unwrap().unwrap()["pane"],
            "%3"
        );
        assert!(exact_match(&list, "fixture", "absent").unwrap().is_none());
    }

    #[test]
    fn linked_panes_dedupe_but_distinct_processes_are_ambiguous() {
        let one = agent("fixture", "saved", "a", "%1");
        assert!(
            exact_match(&[one.clone(), one.clone()], "fixture", "saved")
                .unwrap()
                .is_some()
        );
        assert!(
            exact_match(
                &[one, agent("fixture", "saved", "b", "%2")],
                "fixture",
                "saved"
            )
            .is_err()
        );
    }

    #[test]
    fn invalid_prompt_fails_before_any_launch() {
        for prompt in ["", "  ", "\u{1b}[31m", "hello\rworld"] {
            assert!(validate_prompt(prompt).is_err());
        }
        assert!(validate_prompt(&"a".repeat(65536)).is_ok());
        assert!(validate_prompt(&"a".repeat(65537)).is_err());
        assert!(validate_prompt("line one\n\tline two").is_ok());
    }

    /// A run of a schedule handed to a stand-in worker, away at first, which lists its agent with
    /// `saves_messages: saves`, drops its first `send_message` unanswered and takes any other:
    /// the run's outcome, and each message sent.
    fn handed(saves: bool, refuses: bool) -> (Result<Value>, Vec<Value>) {
        use std::io::{BufRead, BufReader, Write};
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("handed");
        for name in ["XDG_RUNTIME_DIR", "XDG_STATE_HOME"] {
            instance.set_var(name, dir.path());
        }
        instance.set_var("VENDETTA_TEST_SCHEDULE_WORKER_WAIT_MS", "20000");
        let path = instance.run(|| vendetta_protocol_rt::socket_path().unwrap());
        let (tell, sent) = std::sync::mpsc::channel();
        let worker = move || {
            // The run began while no worker listened.
            thread::sleep(Duration::from_millis(300));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
            let mut sends = 0;
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let lines = BufReader::new(stream.try_clone().unwrap()).lines();
                for line in lines.map_while(std::result::Result::ok) {
                    let asked: Value = serde_json::from_str(&line).unwrap();
                    let result = match asked["method"].as_str().unwrap() {
                        "hello" => json!({"protocol": vendetta_protocol::PROTOCOL,
                            "tmux_socket": "/none"}),
                        "list_agents" => json!({"agents": [{"id": "agent-1", "pane": "%1",
                            "saves_messages": saves}]}),
                        "send_message" => {
                            sends += 1;
                            if tell.send(asked["params"].clone()).is_err() {
                                return;
                            }
                            if sends == 1 && !refuses {
                                break;
                            }
                            json!({"id": "agent-1", "submitted": !refuses, "rejected": refuses,
                                "delivery": "waiting", "reason": "busy"})
                        }
                        other => panic!("{other}"),
                    };
                    let answer = json!({"type": "response", "id": asked["id"], "result": result});
                    writeln!(stream, "{answer}").unwrap();
                }
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        };
        thread::spawn(worker);
        let schedule: Schedule = serde_json::from_value(json!({
            "id": "nightly", "enabled": true, "provider": "fixture", "session_id": "one",
            "cwd": "/tmp", "tmux_session": "Work", "prompt": "Look around",
        }))
        .unwrap();
        let outcome = instance.run(|| {
            let ours = |agent: &Value| agent["pane"] == "%1";
            hand_over(&schedule, "Look around", &json!({"action": "live"}), ours)
        });
        (outcome, sent.try_iter().collect())
    }

    #[test]
    fn a_lost_answer_is_asked_for_again_under_the_same_id() {
        let (outcome, sent) = handed(true, false);
        // Kept, and waiting for its agent: that is a success.
        assert_eq!(outcome.unwrap()["delivery"], "waiting");
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert!(sent[0]["request"].is_string());
        assert_eq!(sent[0], sent[1]);
        assert_eq!(
            sent[0]["origin"],
            json!({"kind": "schedule", "name": "nightly"})
        );
    }

    #[test]
    fn a_lost_answer_of_a_message_nobody_saves_is_uncertain_and_never_sent_again() {
        let (outcome, sent) = handed(false, false);
        let error = outcome
            .unwrap_err()
            .downcast::<DispatchUncertain>()
            .unwrap();
        assert_eq!(error.receipt["action"], "live");
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].get("request").is_none());
    }

    #[test]
    fn a_refused_prompt_is_a_certain_failure() {
        let (outcome, sent) = handed(true, true);
        assert!(!outcome.unwrap_err().is::<DispatchUncertain>());
        assert_eq!(sent.len(), 1, "{sent:?}");
    }
}
