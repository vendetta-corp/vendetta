//! Scheduled dispatch keeps durable provider conversations separate from tmux placement.
//! A live exact match always stays in place. Launch/submit errors are deliberately
//! propagated: the durable scheduler must retain its claim and never replay them.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use vendetta_agents::agents::harness_link::{self, HarnessLink};
use vendetta_agents::terminals::terminal::{
    LaunchDestination, LaunchReceipt, Terminal, TerminalRef,
};
use vendetta_harness::wire::LaunchRequest;
use vendetta_protocol::InputBlockReason;
use vendetta_protocol::rpc::conversation::{Origin, OriginKind, SendMessage};
use vendetta_scheduler::{
    DispatchUncertain, NotYet, Placement, Schedule, not_yet, uncertain, validate_prompt,
};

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

/// How long a run waits for a worker that is away, as one restarting is, for the agent in its
/// listing, and for a refusal that may pass ([`NotYet`]); `VENDETTA_TEST_SCHEDULE_WORKER_WAIT_MS` in a test.
fn worker_wait() -> Duration {
    vendetta_protocol::deadline("SCHEDULE_WORKER_WAIT", Duration::from_secs(60))
}
/// How long a listing of the worker may take.
const WORKER_LISTS: Duration = Duration::from_secs(20);
/// How long the worker may take to resume a conversation.
const WORKER_RESUMES: Duration = Duration::from_secs(240);
/// How long the worker may take over one call of a run.
const WORKER_CALL: Duration = Duration::from_secs(60);
/// How long until the worker is asked again.
const WORKER_AGAIN: Duration = Duration::from_millis(200);

fn receipt(schedule: &Schedule, agent: &Value, action: &str) -> Result<Value> {
    let pane = agent["pane"].as_str().unwrap_or_default();
    let window = agent["window"].as_str().unwrap_or_default();
    let target = if pane.is_empty() {
        String::new()
    } else {
        format!(
            "{}:{}.{}",
            field(agent, "tmux_session_id")?,
            field(agent, "window")?,
            field(agent, "pane")?
        )
    };
    Ok(json!({
        "completed": false, "action": action,
        "provider": field(agent, "provider")?, "session_id": field(agent, "session_id")?,
        "server_key": field(agent, "server_key")?,
        "conversation_key": agent["conversation_key"], "pane": pane,
        "session_file": agent["session_file"],
        "window": window, "tmux_session": field(agent, "project")?,
        "target": target,
        "requested_tmux_session": schedule.tmux_session,
        "placement": if action == "live" { "existing_live_agent" } else { "managed" },
    }))
}

/// The run's connection to the worker, made anew once it was lost. A listing's ids belong to the
/// connection it came over.
#[derive(Default)]
struct Worker(Option<vendetta_protocol_rt::Client>);

impl Worker {
    fn call(&mut self, method: &str, arguments: Value, timeout: Duration) -> Result<Value> {
        let client = match self.0.take() {
            Some(client) => client,
            None => worker_client()?,
        };
        let answer = client.call_timeout(method, arguments, timeout);
        let lives = |error: &anyhow::Error| error.is::<vendetta_protocol_rt::Answered>();
        if answer.as_ref().err().is_none_or(lives) {
            self.0 = Some(client);
        }
        answer
    }

    /// This computer's own agents as the worker lists them, each with its transcript: only the
    /// worker asks a server that terminals share, as Codex's, what each of them shows. While it
    /// is away or just started, the run waits.
    fn agents(&mut self) -> Result<Vec<Value>> {
        let mut listed = self
            .call("list_agents", json!({"local": true}), WORKER_LISTS)
            .map_err(not_yet)?;
        whole(&listed).map_err(not_yet)?;
        let mut agents: Vec<Value> = serde_json::from_value(listed["agents"].take())
            .context("Invalid scheduling agent discovery")?;
        // A sandbox's and another person's agents run elsewhere.
        agents.retain(|agent| agent["sandbox"].is_null());
        for agent in &mut agents {
            agent["session_file"] = json!(transcript(agent));
        }
        Ok(agents)
    }
}

/// Fails while the worker, just started, may list too few agents, or one without its terminal.
fn whole(listed: &Value) -> Result<()> {
    ensure!(
        listed["partial"] != true,
        "The worker just started and does not list every agent yet"
    );
    Ok(())
}

/// The transcript the journal has for a listed agent: a Master's own profile keeps it where no
/// search by conversation looks.
fn transcript(agent: &Value) -> Option<std::path::PathBuf> {
    let pid = u32::try_from(agent["pid"].as_u64()?).ok()?;
    vendetta_agents::agents::history::session_file(
        vendetta_protocol_rt::process::boot_id(),
        agent["provider"].as_str()?,
        pid,
        &vendetta_protocol_rt::process::process_start(pid),
        agent["session_id"].as_str()?,
    )
}

/// The one live agent that runs `session`, alone in its pane, or none. Two, as while one is
/// restarted, or another agent beside it, where a prompt could reach the wrong one, may pass.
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
        let key = (
            field(agent, "process_key")?,
            agent["pane"].as_str().unwrap_or_default(),
        );
        if !seen.insert(key) {
            continue;
        }
        if found.is_some() {
            return Err(not_yet(anyhow::anyhow!(
                "Multiple live agents match provider {provider} and exact session {session}; refusing ambiguous dispatch"
            )));
        }
        found = Some(agent);
    }
    if let Some(agent) = found
        && !agent["pane"].as_str().unwrap_or_default().is_empty()
        && agents.iter().any(|other| {
            other["pane"] == agent["pane"]
                && other["server_key"] == agent["server_key"]
                && other["process_key"] != agent["process_key"]
        })
    {
        return Err(not_yet(anyhow::anyhow!(
            "Another agent runs in the pane of exact session {session}; refusing ambiguous dispatch"
        )));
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

/// The folder the schedule's conversation was given since the schedule was made, which it is
/// resumed in.
fn given_folder(schedule: &Schedule) -> Result<Option<String>> {
    let Some(session) = &schedule.session_id else {
        return Ok(None);
    };
    match vendetta_base::harnesses::id_of(&schedule.provider)
        .filter(|p| vendetta_agents::agents::harness::capabilities(p).moves)
    {
        Some(provider) => vendetta_agents::agents::folders::saved(provider, session),
        None => Ok(None),
    }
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
    vendetta_agents::agents::launch::scheduled_master(
        &**host,
        settings,
        &schedule.provider,
        &schedule.cwd,
        destination,
        schedule
            .session_id
            .as_deref()
            .context("No exact master conversation")?,
        saved,
    )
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
fn submit(worker: &mut Worker, schedule: &Schedule, agent: &Value, mode: &str) -> Result<Value> {
    if schedule.master {
        still_master(worker, schedule, agent).map_err(not_yet)?;
    }
    if !guard(schedule)? {
        return Ok(json!({"submitted":false,"suppressed":true,"completed":false}));
    }
    let mut result = receipt(schedule, agent, mode)?;
    let same = |listed: &Value| is_same(agent, listed, mode == "live");
    let (taker, _) = hand_over(schedule, &submitted_text(schedule), &result, same)?;
    // Restarted since this process listed it, it is where it runs now.
    if taker["process_key"] != agent["process_key"]
        && let Ok(moved) = receipt(schedule, &taker, mode)
    {
        result = moved;
    }
    result["submitted"] = json!(true);
    Ok(result)
}

/// Checks that `agent` is the configured Master still.
fn still_master(worker: &mut Worker, schedule: &Schedule, agent: &Value) -> Result<()> {
    let config = vendetta_base::config::load_current()?;
    let current = worker.agents()?;
    let master = unique_master(&current, master_of(&config))?
        .context("Configured master disappeared before submission")?;
    ensure!(
        master["process_key"] == agent["process_key"]
            && master["pane"] == agent["pane"]
            && master["session_id"].as_str() == schedule.session_id.as_deref(),
        "Configured master changed before submission"
    );
    Ok(())
}

/// Whether the worker lists `agent` as `listed`: a `live` one by its conversation, which it goes on
/// with when it is restarted meanwhile, and one this run launched by its exact process and place.
fn is_same(agent: &Value, listed: &Value, live: bool) -> bool {
    let keys: &[&str] = if live && agent["conversation_key"].is_string() {
        &["conversation_key"]
    } else {
        &["process_key", "pane", "session_id"]
    };
    keys.iter().all(|key| listed[*key] == agent[*key])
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
/// the agent `ours` picks from its listing: that agent and `send_message`'s answer once it took
/// the prompt, also as one that waits for its agent. A worker that is away is waited for, and a lost answer
/// asked for again under the same id, which sends nothing twice; one that stays lost is uncertain.
fn hand_over(
    schedule: &Schedule,
    text: &str,
    receipt: &Value,
    ours: impl Fn(&Value) -> bool,
) -> Result<(Value, Value)> {
    let request = vendetta_protocol_rt::process::uuid()?;
    let mut deadline = Instant::now() + worker_wait();
    let mut lost = None;
    loop {
        match offer(schedule, text, &request, lost.is_some(), &ours) {
            Ok(taken) => return Ok(taken),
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
) -> Result<(Value, Value), Untaken> {
    let client = worker_client().map_err(Untaken::NotYet)?;
    let listed = client
        .call_timeout("list_agents", json!({}), WORKER_LISTS)
        .map_err(Untaken::NotYet)?;
    whole(&listed).map_err(Untaken::NotYet)?;
    let agents = listed["agents"].as_array().into_iter().flatten();
    let mut agents = agents.filter(|agent| ours(agent));
    let agent = agents.next().ok_or_else(|| {
        Untaken::NotYet(anyhow::anyhow!("The worker does not list the run's agent"))
    })?;
    if agents.any(|other| other["process_key"] != agent["process_key"]) {
        let error = anyhow::anyhow!("Several live agents run the schedule's conversation");
        return Err(Untaken::NotYet(error));
    }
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
        Ok(sent) if sent["submitted"] == true => Ok((agent.clone(), sent)),
        Ok(sent) => {
            if marked {
                let _ = mark(false);
            }
            let error = anyhow::anyhow!("Scheduled prompt was not submitted: {sent}");
            let reason = sent["reason"]
                .as_str()
                .and_then(InputBlockReason::from_code);
            Err(match reason.is_some_and(InputBlockReason::unreached) {
                true => Untaken::NotYet(error),
                false => Untaken::Refused(error),
            })
        }
        Err(error) if !may_have_arrived(&error) => Err(Untaken::NotYet(error)),
        Err(error) => Err(Untaken::Lost {
            error,
            again: saves,
        }),
    }
}

/// Whether a `send_message` that failed with `error` may have reached the agent: not one never
/// written to the worker, nor one refused with nothing done, by a worker that only just started or for a sandbox not ready.
fn may_have_arrived(error: &anyhow::Error) -> bool {
    match error.downcast_ref::<vendetta_protocol_rt::Answered>() {
        Some(answer) => {
            !answer.0.starts_with(vendetta_protocol::WORKER_STARTING)
                && !vendetta_protocol::sandbox_not_ready(&answer.0)
        }
        None => vendetta_protocol_rt::uncertain(error),
    }
}

/// Waits for the worker, which every run goes through, until it answers and lists every agent:
/// one restarting just as a run is due would else fail it, or hide the agent it is for.
pub(super) fn await_worker() -> Result<()> {
    let deadline = Instant::now() + worker_wait();
    loop {
        let listed = worker_client()
            .and_then(|client| client.call_timeout("list_agents", json!({}), WORKER_LISTS));
        let late = Instant::now() >= deadline;
        match listed {
            Ok(listed) if late || listed["partial"] != true => return Ok(()),
            Err(error) if late => return Err(error),
            _ => thread::sleep(WORKER_AGAIN),
        }
    }
}

/// Waits until the worker, just started or linked again, knows whether the conversation `schedule`
/// goes on with lives at another computer by now; one that never hears stops waiting by itself, within
/// a minute. One that restarts meanwhile waits anew, so it has another.
pub(super) fn await_homes(schedule: &Schedule) -> Result<()> {
    if schedule.session_id.is_none() && !schedule.reuse {
        return Ok(());
    }
    let deadline = Instant::now() + worker_wait() * 2;
    loop {
        let status = worker_client()
            .and_then(|client| client.call_timeout("coordinator_status", json!({}), WORKER_LISTS));
        let late = Instant::now() >= deadline;
        match status {
            Ok(status) if late || status["awaits_homes_ms"].is_null() => return Ok(()),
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

/// Whether a live agent that has not named its conversation yet might run the
/// one an existing-mode schedule would resume: it is in that one's folder, or
/// its command line names it. Any other is another chat's. A new conversation
/// is found by its own launched pane, so none ever blocks it.
fn may_already_run(schedule: &Schedule, before: &[Value]) -> bool {
    let Some(session) = &schedule.session_id else {
        return false;
    };
    let real = |folder: &str| std::fs::canonicalize(folder).unwrap_or_else(|_| folder.into());
    let named = |agent: &Value| {
        agent["pid"]
            .as_u64()
            .and_then(|pid| vendetta_protocol_rt::process::command_line(pid as u32))
            .is_some_and(|line| String::from_utf8_lossy(&line).contains(session.as_str()))
    };
    before.iter().any(|agent| {
        agent["provider"].as_str() == Some(schedule.provider.as_str())
            && agent["session_id"].as_str().is_none_or(str::is_empty)
            && (agent["cwd"]
                .as_str()
                .filter(|cwd| !cwd.is_empty())
                .is_none_or(|cwd| real(cwd) == real(&schedule.cwd))
                || named(agent))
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
/// its provider keeps them, and which began in the schedule's folder or lives there now.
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
    // It goes on in its own folder either way.
    use vendetta_agents::agents::harness::sessions::{began, locate};
    for of in [began, locate] {
        if let Some(found) = of(provider, session_id, hint)?
            && Path::new(&found.cwd) == Path::new(&schedule.cwd)
        {
            return Ok(Some(found.path));
        }
    }
    Ok(None)
}

/// That `harness` answers, asked before a run resumes or starts a conversation of it: a worker just
/// restarted answers for its agents before it has linked their harness's plugin. Any other
/// error is for the call that needs the harness to say.
fn linked(harness: &HarnessLink) -> Result<()> {
    let asked = harness.get().launch(&LaunchRequest::default());
    match asked {
        Err(error) if unlinked(&error) => Err(not_yet(error)),
        _ => Ok(()),
    }
}

/// Whether `error` says that the harness's plugin was not reached: the worker answers so, or
/// the call itself found none.
fn unlinked(error: &anyhow::Error) -> bool {
    match error.downcast_ref::<vendetta_protocol_rt::Answered>() {
        Some(answer) => answer.0.starts_with("harness_unavailable"),
        None => vendetta_harness::rpc::unavailable(error),
    }
}

/// A reusing schedule names the conversation it remembers as `session_id`, or
/// none before its first run. One that is live gets the prompt in place, one
/// that exited is resumed, and one that is gone is replaced by a new agent; the
/// receipt says which it replaced as `replaced: {session_id, reason}`.
///
/// A run refused with nothing started or sent, for what may pass by itself, waits and
/// tries again: a failure would end a one-time schedule.
pub fn dispatch(
    host: &Arc<vendetta_agents::terminals::terminal::Terminals>,
    schedule: &Schedule,
) -> Result<Value> {
    until_settled(|| dispatch_once(host, schedule))
}

/// What `run` came to, tried again for [`worker_wait`] while it is [`NotYet`].
fn until_settled<T>(mut run: impl FnMut() -> Result<T>) -> Result<T> {
    let deadline = Instant::now() + worker_wait();
    loop {
        match run() {
            Err(error) if error.is::<NotYet>() && Instant::now() < deadline => {
                thread::sleep(WORKER_AGAIN);
            }
            settled => return settled,
        }
    }
}

fn dispatch_once(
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
        return dispatch_declared(schedule, &source.folder, agent);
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
    let live = exact_match(&Worker::default().agents()?, &schedule.provider, id)?.is_some();
    let reason = if live {
        None
    } else {
        linked(&harness_link::held(provider)?)?;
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
    if schedule.headless == Some(true) {
        ask["placement"] = json!("headless");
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
fn dispatch_declared(schedule: &Schedule, folder: &str, id: &str) -> Result<Value> {
    let declared = declared_agent(schedule, folder, id)?;
    let session = declared
        .session_id
        .as_deref()
        .filter(|_| declared.provider == schedule.provider)
        .with_context(|| format!("declared_not_running: {id} has no conversation yet"))?;
    let mut worker = Worker::default();
    let listed = worker.agents()?;
    let found = exact_match(&listed, &schedule.provider, session)?;
    if found.is_none() && declared.idle_stopped && !declared.paused && declared.failed.is_none() {
        return wake_declared(&mut worker, schedule, &declared, session, &listed);
    }
    let agent = found
        .with_context(|| not_running(&declared))
        .map_err(|error| match declared.starting {
            Some(_) => not_yet(error),
            None => error,
        })?;
    submit(&mut worker, schedule, agent, "live")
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
    worker: &mut Worker,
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
    linked(&harness_link::held(&schedule.provider)?)?;
    let history = worker
        .call(
            "list_history",
            json!({"conversation_key": key, "limit": 50}),
            WORKER_LISTS,
        )
        .map_err(not_yet)?;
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
    // A refusal is certain; a connection lost once asked may have resumed it, one lost before
    // that has not.
    let resumed = worker
        .call("resume_agent", json!({"id": entry["id"]}), WORKER_RESUMES)
        .map_err(|error| match vendetta_protocol_rt::may_have_run(&error) {
            true => uncertain(error, startup_receipt.clone()),
            false if error.is::<vendetta_protocol_rt::Answered>() => error,
            false => not_yet(error),
        })?;
    let server = field(&resumed, "server_key")
        .map_err(|error| uncertain(error, startup_receipt.clone()))?
        .to_owned();
    let target = resumed["target"].as_str().unwrap_or_default().to_owned();
    let process_key = resumed["process_key"]
        .as_str()
        .filter(|key| !key.is_empty())
        .map(str::to_owned);
    startup_receipt["target"] = json!(target);
    startup_receipt["server_key"] = json!(server);
    let awaited = if target.is_empty() {
        Awaited::Headless {
            server,
            process_key,
            session_id: Some(session.to_owned()),
        }
    } else {
        Awaited::Pane(TerminalRef::new(server, target))
    };
    let mut resuming = schedule.clone();
    resuming.session_id = Some(session.to_owned());
    await_startup(worker, &resuming, before, &awaited, &mut startup_receipt)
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
    let key = if receipt["mode"] == "live" && agent["conversation_key"].is_string() {
        "conversation_key"
    } else {
        "process_key"
    };
    let same = |listed: &Value| listed[key] == agent[key];
    let (taker, sent) = hand_over(schedule, &schedule.prompt, &receipt, same)?;
    receipt["process_key"] = taker["process_key"].clone();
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

/// What a sandbox has of conversation `key`: the agent `ours` picks from its live ones, else the
/// entry to resume it by, else neither, as it is gone. A sandbox the worker has not read yet, as
/// one that just started, is looked at again: what it leaves out may still be there. The history is
/// read first, and an empty one twice: a conversation that ends or is found between two reads is in
/// neither.
fn look_in_sandbox(
    client: &vendetta_protocol_rt::Client,
    sandbox: &str,
    key: &str,
    ours: impl Fn(&Value) -> bool,
) -> Result<(Option<Value>, Option<Value>)> {
    let deadline = Instant::now() + worker_wait();
    let mut empty = false;
    loop {
        let history = client.call_timeout(
            "list_history",
            json!({"conversation_key": key}),
            WORKER_LISTS,
        );
        if let Some(agent) = sandbox_agents(client, sandbox)?.into_iter().find(&ours) {
            return Ok((Some(agent), None));
        }
        let unread = match history {
            Ok(history) => {
                let entries = history["entries"].as_array().into_iter().flatten();
                let entry = entries
                    .into_iter()
                    .find(|entry| entry["conversation_key"] == key);
                match entry {
                    Some(entry) if entry["exited"] != false => {
                        return Ok((None, Some(entry.clone())));
                    }
                    None if history["incomplete"] != true => {
                        if empty {
                            return Ok((None, None));
                        }
                        empty = true;
                        thread::sleep(WORKER_AGAIN);
                        continue;
                    }
                    _ => anyhow::anyhow!("sandbox_unreachable: {sandbox} was not read yet"),
                }
            }
            Err(error) => error,
        };
        empty = false;
        if Instant::now() >= deadline {
            return Err(unread);
        }
        thread::sleep(WORKER_AGAIN);
    }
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
    let entry = match look_in_sandbox(client, sandbox, &key, ours)? {
        (Some(agent), _) => {
            receipt["mode"] = json!("live");
            return send_in_sandbox(schedule, &agent, receipt).map(Some);
        }
        (None, Some(entry)) => entry,
        (None, None) => return Ok(None),
    };
    receipt["mode"] = json!("resumed");
    // A refusal is certain; an ended connection may have resumed it.
    client
        .call_timeout("resume_agent", json!({"id": entry["id"]}), WORKER_RESUMES)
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
    let mut create =
        json!({"project": sandbox, "provider": schedule.provider, "cwd": schedule.cwd});
    if schedule.headless == Some(true) {
        create["placement"] = json!("headless");
    }
    let created = client
        .call_timeout("create_agent", create, Duration::from_secs(240))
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
    let ours = |agent: &Value| {
        ["conversation_key", "process_key"]
            .iter()
            .any(|field| keys.iter().any(|key| agent[*field] == key.as_str()))
    };
    let key = declared.conversation_key().unwrap_or(&keys[0]);
    let (agent, _) =
        look_in_sandbox(&client, sandbox, key, ours).with_context(|| not_running(&declared))?;
    let agent = agent.with_context(|| not_running(&declared))?;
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
    let mut worker = Worker::default();
    let before = worker.agents()?;
    if schedule.master {
        let config = vendetta_base::config::load_current()?;
        if let Some(master) = unique_master(&before, master_of(&config)).map_err(not_yet)? {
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
        return submit(&mut worker, schedule, agent, "live");
    }
    // A Master resumes its exact transcript, in the cwd its header records.
    let resolved;
    let schedule = if schedule.master {
        resolved = master_resume(schedule)?;
        &resolved
    } else if let Some(cwd) = given_folder(schedule)? {
        resolved = Schedule {
            cwd,
            // Of a chat that came from another computer it names that one's.
            session_file: (schedule.session_file.clone()).filter(|file| Path::new(file).is_file()),
            ..schedule.clone()
        };
        &resolved
    } else {
        schedule
    };
    if may_already_run(schedule, &before) {
        return Err(not_yet(anyhow::anyhow!(
            "A live {} process that may run this conversation has no durable session identity yet; refusing a potentially duplicate resume",
            schedule.provider
        )));
    }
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
        "Scheduled cwd must be an existing absolute directory: {}{}",
        schedule.cwd,
        if schedule.session_id.is_some()
            && vendetta_agents::agents::harness::capabilities(provider).moves
        {
            " (`vendetta agent resume KEY --cwd FOLDER` has its conversation go on in another)"
        } else {
            ""
        }
    );

    // No provider's fuzzy picker, last-session default, or new-session fallback
    // is allowed in existing mode: a harness resumes the exact validated file.
    linked(&harness_link::held(provider)?)?;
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
    let headless = if schedule.master {
        false
    } else if let Some(id) = &schedule.session_id {
        vendetta_agents::agents::launch::ran_headless(provider, id)
    } else {
        let in_sandbox = vendetta_base::settings::sandboxes::inside();
        let supports = vendetta_agents::agents::harness::capabilities(provider).headless;
        match schedule.headless {
            Some(true) => {
                ensure!(
                    !in_sandbox,
                    "sandbox_unsupported: a sandbox's agents can't run without a terminal yet"
                );
                ensure!(supports, "{provider} agents can't run without a terminal");
                true
            }
            Some(false) => false,
            None => {
                !in_sandbox
                    && supports
                    && vendetta_agents::agents::harnesses::default_headless(provider)
            }
        }
    };
    let launch = if schedule.master {
        launch_master(
            host,
            schedule,
            saved.as_deref().context("No exact master session file")?,
        )
    } else {
        let without = vendetta_agents::terminals::headless::Headless {
            terminals: host,
            provider,
        };
        let terminal: &dyn Terminal = if headless { &without } else { &**host };
        let args: Vec<&str> = arguments.iter().map(String::as_str).collect();
        terminal.schedule_launch(
            provider,
            &schedule.cwd,
            &schedule.tmux_session,
            &args,
            schedule.session_id.as_deref(),
        )
    };
    let launch = launch.map_err(|error| match error.is::<NotYet>() {
        true => error,
        false => uncertain(error, startup_receipt.clone()),
    })?;
    // What started it is not worth failing the run.
    let origin = vendetta_agents::agents::launch::Origin {
        agent: None,
        schedule: Some(schedule.id.clone()),
    };
    let _ = vendetta_agents::agents::launch::record_origin(&**host, &launch, &origin);
    startup_receipt["target"] = json!(launch.target);
    startup_receipt["server_key"] = json!(launch.server_key);
    startup_receipt["launch_token"] = json!(launch.launch_token);
    let awaited = if launch.target.is_empty() {
        let process_key = launch.process.as_ref().map(|root| {
            vendetta_protocol::process_key(
                vendetta_ui_common::process::boot_id(),
                provider,
                root.pid,
                &root.start,
            )
        });
        Awaited::Headless {
            server: launch.server_key.clone(),
            process_key,
            session_id: schedule.session_id.clone(),
        }
    } else {
        Awaited::Pane(launch.location())
    };
    await_startup(
        &mut worker,
        schedule,
        &before,
        &awaited,
        &mut startup_receipt,
    )
    .map_err(|error| uncertain(error, startup_receipt))
}

/// How [`await_startup`] recognizes the agent a schedule launch started:
/// by its pane in a terminal, or by its process and session without one.
enum Awaited {
    Pane(TerminalRef),
    Headless {
        server: String,
        process_key: Option<String>,
        session_id: Option<String>,
    },
}

/// What [`await_ready`] asks of the worker while waiting for a launched agent.
trait StartupProbe {
    fn list(&mut self) -> Result<Vec<Value>>;
    fn read_input(&mut self, id: &str) -> Result<Value>;
}

impl StartupProbe for Worker {
    fn list(&mut self) -> Result<Vec<Value>> {
        self.agents()
    }
    fn read_input(&mut self, id: &str) -> Result<Value> {
        self.call(
            "read_agent",
            json!({"id": id, "lines": 1, "check_input": true}),
            WORKER_LISTS,
        )
    }
}

fn await_startup(
    worker: &mut Worker,
    schedule: &Schedule,
    before: &[Value],
    awaited: &Awaited,
    startup_receipt: &mut Value,
) -> Result<Value> {
    let agent = await_ready(worker, schedule, before, awaited, startup_receipt)?;
    submit(
        worker,
        schedule,
        &agent,
        if schedule.session_id.is_some() {
            "resumed"
        } else {
            "new"
        },
    )
}

/// Waits for the launched agent to appear with a durable conversation and take
/// input, returning its listed entry; nothing is sent yet. A worker that goes away meanwhile is
/// waited for beyond the agent's own time.
fn await_ready(
    probe: &mut impl StartupProbe,
    schedule: &Schedule,
    before: &[Value],
    awaited: &Awaited,
    startup_receipt: &mut Value,
) -> Result<Value> {
    let (pane, server, process_key, expected_session) = match awaited {
        Awaited::Pane(location) => {
            let pane = location
                .target
                .rsplit_once('.')
                .context("Missing launched pane identity")?
                .1;
            (Some(pane), location.server.as_str(), None, None)
        }
        Awaited::Headless {
            server,
            process_key,
            session_id,
        } => {
            ensure!(
                process_key.is_some() || session_id.is_some(),
                "Missing launched process or session identity"
            );
            (
                None,
                server.as_str(),
                process_key.as_deref(),
                session_id.as_deref(),
            )
        }
    };
    let where_label = match pane {
        Some(pane) => format!("launched pane {pane}"),
        None => "launched headless agent".to_owned(),
    };
    let started = Instant::now();
    let mut deadline = started + startup_timeout();
    let mut last_reason = String::from("No exact durable conversation was discovered.");
    loop {
        let current = probe.list().unwrap_or_else(|error| {
            deadline = started + startup_timeout() + worker_wait();
            last_reason = format!("{error:#}");
            Vec::new()
        });
        let mut launched = current.iter().filter(|agent| {
            if agent["server_key"].as_str() != Some(server) {
                return false;
            }
            if let Some(pane) = pane {
                agent["pane"].as_str() == Some(pane)
            } else if let Some(pk) = process_key {
                agent["process_key"].as_str() == Some(pk)
            } else {
                agent["provider"].as_str() == Some(schedule.provider.as_str())
                    && agent["session_id"].as_str() == expected_session
            }
        });
        if let Some(agent) = launched.next() {
            ensure!(
                launched.next().is_none(),
                "Multiple agents appeared for {where_label}"
            );
            ensure!(
                agent["provider"].as_str() == Some(schedule.provider.as_str()),
                "Unexpected provider for {where_label}"
            );
            if let Awaited::Pane(location) = awaited {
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
            }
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
                match probe.read_input(field(agent, "id")?) {
                    Ok(status) if status["input_ready"] == true => return Ok(agent.clone()),
                    Ok(status) => {
                        last_reason = blocked_words(&status);
                        ensure!(
                            !matches!(
                                status["input_blocked_reason"].as_str(),
                                Some("approval" | "question_pending")
                            ),
                            "Scheduled startup requires human interaction; no prompt sent. {last_reason}"
                        );
                    }
                    // Listed as a wrapper that has since exec'd the provider, or gone, or the
                    // worker is: nothing was sent, so list again.
                    Err(error) => last_reason = format!("{error:#}"),
                }
            }
        }
        ensure!(
            Instant::now() < deadline,
            "Timed out waiting for safe input on {where_label}; no prompt sent. {last_reason}"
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
            headless: None,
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
            headless: None,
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

    #[test]
    fn a_schedule_follows_its_conversation_into_the_folder_that_was_given() {
        vendetta_layers_testing::serve();
        let strict = vendetta_layers_testing::STRICT;
        let id = "scheduled-in-another-folder";
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let path = dir.path().join("scheduled.jsonl");
        let header = json!({"type":"session","id":id,"cwd":"/renamed"});
        std::fs::write(&path, format!("{header}\n")).unwrap();
        let mut schedule: Schedule = serde_json::from_value(json!({
            "id": "daily", "cron": "0 6 * * *", "enabled": true, "provider": strict, "session_id": id,
            "session_file": path, "reuse": true, "cwd": "/renamed", "tmux_session": "dot", "prompt": "check",
        }))
        .unwrap();
        assert_eq!(given_folder(&schedule).unwrap(), None);
        let now = dir.path().to_str().unwrap();
        vendetta_agents::agents::folders::save(strict, id, now).unwrap();
        // Still the schedule's own, not one to replace with a new agent.
        let found = reusable(&schedule, id, Some(&path)).unwrap().unwrap();
        assert_eq!(found, std::fs::canonicalize(&path).unwrap());
        assert!(saved_session(&schedule).is_err());
        schedule.cwd = given_folder(&schedule).unwrap().unwrap();
        assert_eq!(schedule.cwd, now);
        assert!(saved_session(&schedule).unwrap().is_some());
        // Set to that folder too, it keeps its conversation; to a third, it has none there.
        assert_eq!(reusable(&schedule, id, Some(&path)).unwrap(), Some(found));
        schedule.cwd = "/third".into();
        assert_eq!(reusable(&schedule, id, Some(&path)).unwrap(), None);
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
            headless: None,
            placement: None,
        };
        let starting = |cwd: &str| {
            let mut starting = agent("claude", "", "p1", "%1");
            starting["cwd"] = json!(cwd);
            starting
        };
        let unidentified = [starting("/"), agent("fixture", "x", "p2", "%2")];
        assert!(!may_already_run(&schedule, &unidentified));
        schedule.session_id = Some("977e0895-9d0d-429f-976b-2241cf573f0a".into());
        assert!(may_already_run(&schedule, &unidentified));
        assert!(may_already_run(&schedule, &[starting("")]), "unknown");
        assert!(!may_already_run(&schedule, &[starting("/elsewhere")]));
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
    fn only_a_refusal_that_may_pass_is_tried_again() {
        let instance = vendetta_instance::Instance::new("refused");
        instance.set_var("VENDETTA_TEST_SCHEDULE_WORKER_WAIT_MS", "500");
        let tried = |errors: Vec<anyhow::Error>| {
            let (mut errors, mut tries) = (errors.into_iter(), 0);
            let outcome = instance.run(|| {
                until_settled(|| {
                    tries += 1;
                    errors.next().map_or(Ok(()), Err)
                })
            });
            (outcome.map_err(|error| error.to_string()), tries)
        };
        let passing = || not_yet(anyhow::anyhow!("starting"));
        assert_eq!(tried(vec![passing()]), (Ok(()), 2));
        let certain = anyhow::anyhow!("gone");
        assert_eq!(tried(vec![certain]), (Err("gone".into()), 1));
        // Refused once its agent was launched, it may have been sent.
        let launched = uncertain(passing(), json!({}));
        assert_eq!(tried(vec![launched]).1, 1);
        let (outcome, tries) = tried((0..100).map(|_| passing()).collect());
        assert_eq!(outcome, Err("starting".into()));
        assert!(tries > 1, "{tries}");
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
            .unwrap_err()
            .is::<NotYet>()
        );
        // Beside another agent in its pane, a prompt could reach the wrong one.
        let beside = [
            agent("fixture", "saved", "a", "%1"),
            agent("codex", "", "b", "%1"),
        ];
        let error = exact_match(&beside, "fixture", "saved").unwrap_err();
        assert!(error.is::<NotYet>(), "{error:#}");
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

    /// Runs `run` against a stand-in worker, away at first, which answers each call by `answer`;
    /// with none it drops the connection.
    fn beside<T>(
        wait_ms: &str,
        answer: impl FnMut(&str, &Value) -> Option<Value> + Send + 'static,
        run: impl FnOnce() -> T,
    ) -> T {
        use std::io::{BufRead, BufReader, Write};
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("beside");
        for name in ["XDG_RUNTIME_DIR", "XDG_STATE_HOME"] {
            instance.set_var(name, dir.path());
        }
        instance.set_var("VENDETTA_TEST_SCHEDULE_WORKER_WAIT_MS", wait_ms);
        let path = instance.run(|| vendetta_protocol_rt::socket_path().unwrap());
        let answer = Arc::new(std::sync::Mutex::new(answer));
        thread::spawn(move || {
            // sleep-ok: the run begins while no worker listens, which nothing tells.
            thread::sleep(Duration::from_millis(300));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let answer = answer.clone();
                thread::spawn(move || {
                    let lines = BufReader::new(stream.try_clone().unwrap()).lines();
                    for line in lines.map_while(std::result::Result::ok) {
                        let asked: Value = serde_json::from_str(&line).unwrap();
                        let result = match asked["method"].as_str().unwrap() {
                            "hello" => Some(json!({"protocol": vendetta_protocol::PROTOCOL,
                            "tmux_socket": "/none"})),
                            method => answer.lock().unwrap()(method, &asked["params"]),
                        };
                        let Some(result) = result else { break };
                        let reply = match result.get("error") {
                            Some(error) => {
                                json!({"type": "response", "id": asked["id"], "error": error})
                            }
                            None => {
                                json!({"type": "response", "id": asked["id"], "result": result})
                            }
                        };
                        if writeln!(stream, "{reply}").is_err() {
                            break;
                        }
                    }
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                });
            }
        });
        instance.run(run)
    }

    fn nightly() -> Schedule {
        serde_json::from_value(json!({
            "id": "nightly", "enabled": true, "provider": "fixture", "session_id": "one",
            "cwd": "/tmp", "tmux_session": "Work", "prompt": "Look around",
        }))
        .unwrap()
    }

    /// The answer of a worker that runs no agent.
    fn runs_nothing(method: &str, _: &Value) -> Option<Value> {
        assert_eq!(method, "list_agents");
        Some(json!({"agents": []}))
    }

    fn resumes(file: &Path, folder: &Path) -> Schedule {
        serde_json::from_value(json!({
            "id": "test", "cron": "* * * * *", "enabled": true,
            "provider": "fixture", "session_id": "expected-session",
            "session_file": file, "cwd": folder,
            "tmux_session": "isolated-test", "prompt": "never delivered",
        }))
        .unwrap()
    }

    #[test]
    fn wrong_saved_header_is_rejected_before_tmux_creation() {
        vendetta_layers_testing::serve();
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let saved = directory.path().join("saved.jsonl");
        let header = json!({"type": "session", "id": "other-session", "cwd": directory.path()});
        std::fs::write(&saved, format!("{header}\n")).unwrap();
        let schedule = resumes(&saved, directory.path());
        let socket = directory.path().join("absent.sock");
        beside("20000", runs_nothing, || {
            let host = vendetta_agents::terminals::terminal::at(&socket);
            let error = dispatch(&host, &schedule).unwrap_err().to_string();
            assert!(
                error.contains("Transcript header does not match"),
                "{error}"
            );
            std::fs::remove_file(&saved).unwrap();
            let error = dispatch(&host, &schedule).unwrap_err().to_string();
            assert!(error.contains("Transcript file is unavailable"), "{error}");
        });
        assert!(!socket.exists());
    }

    /// A run that has to resume the Master while a start of it still settles: refused with nothing
    /// launched, it waits, and the Master that start brings gets the prompt, once.
    #[test]
    fn a_run_waits_for_a_starting_master_and_reaches_it_once() {
        use vendetta_agents::agents::master_start;
        vendetta_layers_testing::serve();
        crate::above::install();
        for (by_plugin, settles) in [(true, true), (true, false), (false, true)] {
            let directory = vendetta_layers_testing::tempdir().unwrap();
            let config = directory.path().join("config.toml");
            let given = "[master.start]\ncommand = ['fixture']\n\
                [harnesses.fixture]\ncommand = ['/bin/sh']\n";
            std::fs::write(&config, given).unwrap();
            let socket = directory.path().join("absent.sock");
            let saved = directory.path().join("saved.jsonl");
            let data = directory.path().join("data");
            let (tell, sent) = std::sync::mpsc::channel();
            let mut lists = 0;
            let answer = move |method: &str, params: &Value| match method {
                "list_agents" => {
                    lists += 1;
                    let listed = lists > 1 && settles;
                    let master = json!({"id": "agent-1", "provider": "fixture", "master": true,
                        "project": vendetta_protocol::CHATS, "session_id": "expected-session",
                        "conversation_key": "chat", "process_key": "one", "server_key": "tmux",
                        "tmux_session_id": "$1", "window": "@1", "pane": "%1", "pid": 0,
                        "saves_messages": true});
                    Some(json!({"agents": if listed { vec![master] } else { vec![] }}))
                }
                "send_message" => {
                    tell.send(params["text"].clone()).unwrap();
                    Some(json!({"submitted": true}))
                }
                other => panic!("{other}"),
            };
            let outcome = beside(if settles { "20000" } else { "1000" }, answer, || {
                vendetta_instance::current()
                    .unwrap()
                    .set_var("XDG_DATA_HOME", &data);
                let folder = vendetta_protocol_rt::master_directory();
                std::fs::create_dir_all(&folder).unwrap();
                let header = json!({"type": "session", "id": "expected-session", "cwd": folder});
                std::fs::write(&saved, format!("{header}\n")).unwrap();
                vendetta_base::config::set_running(Some(config.clone()));
                let master = vendetta_base::config::load_current().unwrap().master;
                master_start::configure(&master, Some(&socket), Some(config.clone())).unwrap();
                let _starting =
                    master_start::Guard::acquire(&socket, vendetta_protocol::CHATS).unwrap();
                let schedule = Schedule {
                    master: by_plugin,
                    tmux_session: vendetta_protocol::CHATS.into(),
                    ..resumes(&saved, &folder)
                };
                let host = vendetta_agents::terminals::terminal::at(&socket);
                let outcome = dispatch(&host, &schedule);
                vendetta_base::config::set_running(None);
                outcome
            });
            let sent: Vec<Value> = sent.try_iter().collect();
            if settles {
                assert_eq!(outcome.unwrap()["submitted"], true);
                assert_eq!(sent, ["never delivered"]);
            } else {
                let error = outcome.unwrap_err();
                assert!(error.is::<NotYet>(), "{error:#}");
                assert!(error.to_string().contains("already in progress"), "{error}");
                assert!(sent.is_empty(), "{sent:?}");
            }
            assert!(!socket.exists());
        }
    }

    /// The scheduler runs on while the config changes: a run launches with the
    /// harness settings of its own time.
    #[test]
    fn a_run_reads_the_harness_settings_anew() {
        vendetta_layers_testing::serve();
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let config = directory.path().join("config.toml");
        let schedule = resumes(&directory.path().join("gone.jsonl"), directory.path());
        beside("20000", runs_nothing, || {
            let host =
                vendetta_agents::terminals::terminal::at(&directory.path().join("absent.sock"));
            vendetta_base::config::set_running(Some(config.clone()));
            // What the next run launches with, once one ran with `text` as the config.
            let after = |text: &str| {
                std::fs::write(&config, text).unwrap();
                dispatch(&host, &schedule).unwrap_err();
                let policy = vendetta_agents::agents::harnesses::policy("fixture").unwrap();
                (policy.arguments, policy.environment)
            };
            let given = after("[harnesses.fixture]\nargs = ['--given']\nenv = { A = '1' }\n");
            assert_eq!(given, (vec!["--given".into()], vec!["A=1".into()]));
            // One that doesn't read changes nothing.
            assert_eq!(after("[harnesses.fixture\n"), given);
            assert_eq!(after(""), (Vec::new(), Vec::new()));
            vendetta_base::config::set_running(None);
        });
    }

    /// A run for a live agent, `chat`, handed to a worker that lists `agents` and answers the
    /// `send_message`s with `answers`, then takes any: the outcome, and each message sent.
    fn handed(
        wait_ms: &str,
        agents: Value,
        answers: Vec<Option<Value>>,
    ) -> (Result<(Value, Value)>, Vec<Value>) {
        let (tell, sent) = std::sync::mpsc::channel();
        let mut answers = answers.into_iter();
        let took = json!({"id": "agent-1", "submitted": true, "delivery": "waiting",
            "reason": "busy"});
        let answer = move |method: &str, params: &Value| match method {
            "list_agents" => Some(json!({"agents": agents})),
            "send_message" => {
                tell.send(params.clone()).unwrap();
                answers.next().unwrap_or(Some(took.clone()))
            }
            other => panic!("{other}"),
        };
        let agent = json!({"conversation_key": "chat", "process_key": "before"});
        let outcome = beside(wait_ms, answer, || {
            let ours = |listed: &Value| is_same(&agent, listed, true);
            hand_over(&nightly(), "Look around", &json!({"action": "live"}), ours)
        });
        (outcome, sent.try_iter().collect())
    }

    /// `chat`'s agent as the worker lists it.
    fn listed(process: &str, saves: bool) -> Value {
        json!({"id": "agent-1", "conversation_key": "chat", "process_key": process,
            "saves_messages": saves})
    }

    #[test]
    fn an_agent_restarted_since_it_was_listed_gets_the_prompt_and_two_never_do() {
        let (outcome, sent) = handed("20000", json!([listed("after", true)]), vec![]);
        assert_eq!(outcome.unwrap().0["process_key"], "after");
        assert_eq!(sent.len(), 1, "{sent:?}");

        let two = json!([listed("after", true), listed("before", true)]);
        let (outcome, sent) = handed("600", two, vec![]);
        let error = outcome.unwrap_err();
        assert!(
            error.to_string().starts_with("Several live agents"),
            "{error:#}"
        );
        assert!(sent.is_empty(), "{sent:?}");

        // One this run launched is that very process.
        let agent = listed("before", true);
        assert!(!is_same(&agent, &listed("after", true), false));
    }

    /// Its chat has no terminal in that listing yet, and would be refused for good.
    #[test]
    fn a_prompt_goes_only_by_a_whole_listing() {
        let (tell, sent) = std::sync::mpsc::channel();
        let mut asked = 0;
        let answer = move |method: &str, _: &Value| {
            if method == "send_message" {
                tell.send(asked).unwrap();
                return Some(json!({"submitted": true}));
            }
            asked += 1;
            Some(json!({"agents": [listed("before", false)], "partial": asked < 3}))
        };
        let agent = listed("before", false);
        beside("20000", answer, || {
            let ours = |listed: &Value| is_same(&agent, listed, true);
            hand_over(&nightly(), "Look around", &json!({"action": "live"}), ours).unwrap();
        });
        assert_eq!(sent.try_iter().collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn a_run_finds_its_agents_in_the_workers_listing_once_that_is_whole() {
        let mut asked = 0;
        let answer = move |method: &str, params: &Value| {
            assert_eq!((method, params), ("list_agents", &json!({"local": true})));
            asked += 1;
            let mut listed = json!({"agents": [
                agent("fixture", "chat", "own", "%1"),
                {"provider": "fixture", "session_id": "chat", "process_key": "p", "pane": "",
                    "sandbox": {"name": "box"}},
            ]});
            match asked {
                1 => listed["partial"] = json!(true),
                // It restarts just then.
                2 => return None,
                _ => {}
            }
            Some(listed)
        };
        beside("20000", answer, || {
            let mut worker = Worker::default();
            assert!(worker.agents().unwrap_err().is::<NotYet>(), "away");
            while worker_client().is_err() {
                thread::sleep(WORKER_AGAIN);
            }
            for _ in 0..2 {
                assert!(worker.agents().unwrap_err().is::<NotYet>());
            }
            let agents = worker.agents().unwrap();
            assert_eq!(agents.len(), 1, "{agents:?}");
            assert_eq!(agents[0]["process_key"], "own");
        });
    }

    #[test]
    fn a_launched_agent_is_waited_for_while_the_worker_goes_away() {
        let mut asked = Vec::new();
        let answer = move |method: &str, params: &Value| {
            asked.push(method.to_owned());
            let times = asked.iter().filter(|other| *other == method).count();
            match (method, times) {
                ("list_agents", 1) | ("read_agent", 2) => None,
                ("list_agents", _) => {
                    let mut own = agent("fixture", "one", "own", "%1");
                    for (key, value) in [
                        ("id", "agent-1"),
                        ("server_key", "s"),
                        ("window", "@1"),
                        ("tmux_session_id", "$1"),
                        ("project", "Work"),
                    ] {
                        own[key] = json!(value);
                    }
                    Some(json!({"agents": [own]}))
                }
                ("read_agent", 1) => Some(json!({"error": "Unknown agent handle"})),
                ("read_agent", _) => {
                    assert_eq!(params["check_input"], true);
                    Some(json!({"input_ready": times > 3}))
                }
                _ => panic!("{method}"),
            }
        };
        let found = beside("20000", answer, || {
            let awaited = Awaited::Pane(TerminalRef::new("s".into(), "$1:@1.%1".into()));
            let mut receipt = json!({});
            await_ready(
                &mut Worker::default(),
                &nightly(),
                &[],
                &awaited,
                &mut receipt,
            )
        });
        assert_eq!(found.unwrap()["process_key"], "own");
    }

    #[test]
    fn a_sandbox_not_ready_was_sent_nothing_and_is_asked_again() {
        let busy = json!({"error": "sandbox_updating: box is being updated"});
        let agents = json!([listed("before", false)]);
        let (outcome, sent) = handed("20000", agents, vec![Some(busy)]);
        outcome.unwrap();
        assert_eq!(sent.len(), 2, "{sent:?}");
    }

    /// A reusing run in a sandbox whose worker reads it at the look `read`: what it did, the
    /// conversation live there from then on when `lives`, and how often it was sent to.
    fn reused(wait_ms: &str, read: usize, lives: bool) -> (Result<Option<Value>>, usize) {
        let inner = vendetta_protocol::conversation_key("", "fixture", 0, "", "one");
        let key = vendetta_protocol::sandbox_key("box", &inner).unwrap();
        let (tell, sent) = std::sync::mpsc::channel();
        let mut looks = 0;
        let answer = move |method: &str, params: &Value| match method {
            "list_history" => {
                assert_eq!(params["conversation_key"], key.as_str());
                looks += 1;
                let mut history = json!({"entries": []});
                // The sandbox is read just after this answer.
                if looks <= read {
                    history["incomplete"] = json!(true);
                }
                Some(history)
            }
            "list_agents" if lives && looks >= read => Some(json!({"agents": [{
                "id": "agent-1", "conversation_key": key, "process_key": "p",
                "saves_messages": true, "sandbox": {"name": "box"}}]})),
            "list_agents" => Some(json!({"agents": []})),
            "send_message" => {
                tell.send(()).unwrap();
                Some(json!({"id": "agent-1", "submitted": true}))
            }
            other => panic!("{other}"),
        };
        let outcome = beside(wait_ms, answer, || {
            await_worker()?;
            reuse_in_sandbox(&worker_client()?, "box", &nightly(), "one")
        });
        (outcome, sent.try_iter().count())
    }

    #[test]
    fn a_run_waits_until_the_worker_knows_where_its_conversation_lives() {
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = asked.clone();
        let answer = move |method: &str, _: &Value| {
            assert_eq!(method, "coordinator_status");
            let before = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match before {
                // It restarts just then: the connection ends without an answer.
                1 => None,
                0 | 2 => Some(json!({"state": "linking", "awaits_homes_ms": 50})),
                _ => Some(json!({"state": "linked"})),
            }
        };
        let new = Schedule {
            session_id: None,
            ..nightly()
        };
        beside("20000", answer, || {
            // A new conversation lives nowhere yet: nobody is asked.
            await_homes(&new).unwrap();
            while worker_client().is_err() {
                thread::sleep(WORKER_AGAIN);
            }
            await_homes(&nightly()).unwrap();
        });
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 4);
    }

    #[test]
    fn a_run_waits_for_that_word_only_so_long() {
        let waits = |answer: fn() -> Option<Value>| {
            beside(
                "400",
                move |_, _| answer(),
                || {
                    while worker_client().is_err() {
                        thread::sleep(WORKER_AGAIN);
                    }
                    await_homes(&nightly())
                },
            )
        };
        waits(|| Some(json!({"awaits_homes_ms": 50}))).unwrap();
        waits(|| None).unwrap_err();
    }

    #[test]
    fn a_sandbox_not_read_yet_never_reads_as_a_deleted_conversation() {
        let (outcome, sent) = reused("20000", 3, true);
        assert_eq!(outcome.unwrap().unwrap()["mode"], "live");
        assert_eq!(sent, 1);
        // Read, and not there: gone.
        let (outcome, sent) = reused("20000", 2, false);
        assert!(outcome.unwrap().is_none());
        assert_eq!(sent, 0);
        // Never read: the run fails, and nothing takes its conversation's place.
        let (outcome, sent) = reused("600", usize::MAX, false);
        assert!(
            outcome
                .unwrap_err()
                .to_string()
                .contains("was not read yet")
        );
        assert_eq!(sent, 0);
    }

    #[test]
    fn a_lost_answer_is_asked_for_again_under_the_same_id() {
        let (outcome, sent) = handed("20000", json!([listed("before", true)]), vec![None]);
        // Kept, and waiting for its agent: that is a success.
        assert_eq!(outcome.unwrap().1["delivery"], "waiting");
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
        let (outcome, sent) = handed("20000", json!([listed("before", false)]), vec![None]);
        let error = outcome
            .unwrap_err()
            .downcast::<DispatchUncertain>()
            .unwrap();
        assert_eq!(error.receipt["action"], "live");
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(sent[0].get("request").is_none());
    }

    /// The worker's answer that nothing was sent, for `reason`.
    fn blocked(reason: &str) -> Option<Value> {
        Some(json!({"id": "agent-1", "submitted": false, "rejected": true, "reason": reason}))
    }

    #[test]
    fn a_refused_prompt_is_a_certain_failure() {
        for reason in ["terminal_prompt", "question_pending", "unavailable"] {
            let (outcome, sent) = handed(
                "20000",
                json!([listed("before", true)]),
                vec![blocked(reason)],
            );
            let error = outcome.unwrap_err();
            assert!(!error.is::<DispatchUncertain>(), "{error:#}");
            assert!(error.to_string().contains(reason), "{error:#}");
            assert_eq!(sent.len(), 1, "{sent:?}");
        }
    }

    /// A worker just restarted lists the chats of a harness whose plugin it has not linked yet.
    #[test]
    fn a_chat_not_reached_for_a_moment_was_sent_nothing_and_gets_the_prompt_once() {
        let chat = json!([listed("before", false)]);
        let passing = [
            "harness_unavailable",
            "conversation_unknown",
            "unknown_state",
            "screen_unread",
            "native_inspection",
            "busy",
        ];
        let answers = passing.map(blocked).to_vec();
        let (outcome, sent) = handed("20000", chat.clone(), answers);
        outcome.unwrap();
        assert_eq!(sent.len(), passing.len() + 1, "{sent:?}");

        // One that stays so is a failure which says why, not one that may have been sent.
        let never = vec![blocked("harness_unavailable"); 200];
        let error = handed("600", chat, never).0.unwrap_err();
        assert!(!error.is::<DispatchUncertain>(), "{error:#}");
        assert!(
            error.to_string().contains("harness_unavailable"),
            "{error:#}"
        );
    }

    /// Before it resumes or starts a chat, a run asks the harness, which a worker just
    /// restarted has not linked yet.
    #[test]
    fn a_harness_not_linked_yet_is_waited_for_before_a_launch() {
        use vendetta_agents::agents::harness_link::Relay;
        use vendetta_harness::rpc::Through;
        let mut asked = 0;
        let answer = move |method: &str, params: &Value| {
            assert_eq!(
                (method, &params["harness"]),
                ("harness_call", &json!("codex"))
            );
            asked += 1;
            Some(match asked {
                1 | 2 => json!({"error": "harness_unavailable: Codex is not running"}),
                _ => json!({"arguments": [], "environment": []}),
            })
        };
        let codex = HarnessLink::Relayed(Through(Relay("codex".into())));
        beside("20000", answer, || {
            while worker_client().is_err() {
                thread::sleep(WORKER_AGAIN);
            }
            for _ in 0..2 {
                let error = linked(&codex).unwrap_err();
                assert!(error.is::<NotYet>(), "{error:#}");
                assert!(error.to_string().contains("not running"), "{error:#}");
            }
            linked(&codex).unwrap();
        });
    }

    #[test]
    fn await_startup_finds_headless_launch_without_a_pane_and_exact_match_allows_peers() {
        struct MockProbe {
            agents: Vec<Value>,
            ready: bool,
        }
        impl StartupProbe for MockProbe {
            fn list(&mut self) -> Result<Vec<Value>> {
                Ok(self.agents.clone())
            }
            fn read_input(&mut self, _id: &str) -> Result<Value> {
                Ok(json!({"input_ready": self.ready}))
            }
        }

        let server = "headless:keeper,1,1,boot1";
        let peer = json!({
            "id": "agent-other",
            "provider": "claude",
            "session_id": "sess-other",
            "process_key": "pk-other",
            "conversation_key": "ck-other",
            "server_key": server,
            "pane": "",
            "window": "",
            "tmux_session_id": "",
            "project": "Work",
            "headless": true,
        });
        let target = json!({
            "id": "agent-1",
            "provider": "claude",
            "session_id": "sess-1",
            "process_key": "pk-1",
            "conversation_key": "ck-1",
            "server_key": server,
            "pane": "",
            "window": "",
            "tmux_session_id": "",
            "project": "Work",
            "headless": true,
        });
        // Two headless agents share empty pane and server_key without tripping the same-pane guard.
        let list = [peer.clone(), target.clone()];
        assert_eq!(
            exact_match(&list, "claude", "sess-1").unwrap().unwrap()["process_key"],
            "pk-1"
        );

        let mut probe = MockProbe {
            agents: vec![peer, target],
            ready: true,
        };
        let mut schedule = nightly();
        schedule.provider = "claude".into();
        schedule.session_id = None;
        let mut startup_receipt = json!({});
        let awaited = Awaited::Headless {
            server: server.into(),
            process_key: Some("pk-1".into()),
            session_id: None,
        };
        let found =
            await_ready(&mut probe, &schedule, &[], &awaited, &mut startup_receipt).unwrap();
        assert_eq!(found["process_key"], "pk-1");
        assert_eq!(startup_receipt["session_id"], "sess-1");
        assert_eq!(startup_receipt["pane"], "");
        assert_eq!(startup_receipt["target"], "");

        // Resumed headless agent known only by session_id also resolves.
        schedule.session_id = Some("sess-1".into());
        let resumed_awaited = Awaited::Headless {
            server: server.into(),
            process_key: None,
            session_id: Some("sess-1".into()),
        };
        let found = await_ready(
            &mut probe,
            &schedule,
            &[],
            &resumed_awaited,
            &mut startup_receipt,
        )
        .unwrap();
        assert_eq!(found["session_id"], "sess-1");
    }
}
