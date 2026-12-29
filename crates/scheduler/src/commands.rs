//! CLI/RPC schedule commands (`Add`, `Update`, `List`, `Enable`, `Disable`, `RunNow`, etc.).

use crate::dispatch::execute;
use crate::state::{
    MAX_SCHEDULES, Paths, SCHEDULE_PREFIX, absolute, check_expected, conversation_of, find,
    found_conversation, known_harness, normalize_given_at, seed, validate_changed_at, validate_id,
    validate_new,
};
use crate::sync::store;
use crate::worker::{run, start, stop, worker_running};
use crate::{
    Agents, Placement, Record, Removed, Saved, Schedule, Status, StatusRecord, Worker,
    describe_cron, next_run,
};
use anyhow::{Context, Result, bail, ensure};
use chrono::{Local, SecondsFormat, Utc};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

/// A harness id, as `--provider` takes it.
pub(crate) fn harness_id(id: &str) -> Result<String> {
    vendetta_protocol::ProviderId::new(id).map(|id| id.to_string())
}

// What `schedule add` and `update` take, and `create_schedule` and
// `update_schedule` through [`ScheduleConfig`].
#[derive(clap::Args)]
#[command(group(clap::ArgGroup::new("when").args(["cron", "at", "on_demand"]).required(true)))]
#[command(group(clap::ArgGroup::new("conversation").args(["new", "reuse", "reuse_from", "session_id"])))]
pub struct ScheduleArgs {
    /// Its name, up to 256 bytes: [`crate::cli::Named`] takes it.
    #[arg(skip)]
    pub id: String,
    /// Five-field cron: minute, hour, day, month, weekday.
    #[arg(long)]
    pub cron: Option<String>,
    /// One time: RFC 3339 with an offset and whole seconds, or a plain local
    /// time, such as `in 20 minutes`, `tomorrow 09:00`, `friday 6pm`, or
    /// `2026-12-03 14:30`; one already past, or that a clock change skips or
    /// repeats, is refused.
    #[arg(long)]
    pub at: Option<String>,
    /// No time of its own: it runs only when run now, or by a plugin's trigger, such as a webhook.
    #[arg(long)]
    pub on_demand: bool,
    /// IANA time zone for --cron, such as Europe/Athens; defaults to UTC.
    #[arg(long, requires = "cron")]
    pub timezone: Option<String>,
    /// Defaults to [harnesses].default for --new and --reuse; required for --session-id.
    #[arg(long, value_parser = harness_id)]
    pub provider: Option<String>,
    /// Resume this exact conversation each time. With none of --new,
    /// --reuse, and --session-id, `add` from an agent schedules its own
    /// conversation, folder, and project.
    #[arg(long, requires = "provider")]
    pub session_id: Option<String>,
    /// Start a new agent each time.
    #[arg(long)]
    pub new: bool,
    /// Start a new agent the first time, then prompt that same conversation
    /// each time: in place while it runs, resumed once it exited, and a new
    /// one only after it was deleted.
    #[arg(long)]
    pub reuse: bool,
    /// Reuse, starting from this conversation key (`vendetta agent list`
    /// shows them) instead of a new agent.
    #[arg(long, value_name = "KEY")]
    pub reuse_from: Option<String>,
    /// The conversation's session file, for providers that resume by file.
    #[arg(long, requires = "session_id")]
    pub session_file: Option<String>,
    /// The folder the agent works in.
    #[arg(long, conflicts_with = "project_id")]
    pub cwd: Option<PathBuf>,
    /// The project (tmux session) whose Agents tab it opens in.
    #[arg(long, conflicts_with = "project_id")]
    pub tmux_session: Option<String>,
    /// What the agent is told, sent literally.
    #[arg(long)]
    pub prompt: String,
    /// Run in this project's checkout instead (`vendetta project list` shows
    /// ids): on `--place`, else its default place, cloned there first when
    /// it has none.
    #[arg(long = "project", value_name = "ID")]
    pub project_id: Option<String>,
    /// Where it runs: `host` (this worker) or a sandbox, or, with a
    /// coordinator, another worker or one of its sandboxes (`WORKER`,
    /// `WORKER/SANDBOX`).
    #[arg(long, requires = "project_id")]
    pub place: Option<String>,
    /// A folder inside the checkout.
    #[arg(long, requires = "project_id")]
    pub subdir: Option<String>,
    /// The host of [hosts] a run makes the project's own sandbox
    /// place on, when it has none yet.
    #[arg(long = "host", value_name = "HOST", requires = "project_id")]
    pub on_host: Option<String>,
    /// Start a new agent headless (without a terminal), for a harness that can.
    #[arg(long, conflicts_with_all = ["session_id", "regular"])]
    pub headless: bool,
    /// Start a new agent regular (in a terminal), overriding any headless default.
    #[arg(long, conflicts_with_all = ["session_id", "headless"])]
    pub regular: bool,
}

impl From<vendetta_protocol::rpc::schedules::ScheduleConfig> for ScheduleArgs {
    fn from(config: vendetta_protocol::rpc::schedules::ScheduleConfig) -> Self {
        Self {
            id: config.id,
            cron: config.cron,
            at: config.at,
            on_demand: config.on_demand,
            timezone: config.timezone,
            provider: config.provider,
            session_id: config.session_id,
            new: config.new,
            reuse: config.reuse,
            reuse_from: config.reuse_from,
            session_file: config.session_file,
            cwd: Some(config.cwd).filter(|cwd| !cwd.as_os_str().is_empty()),
            tmux_session: Some(config.tmux_session).filter(|name| !name.is_empty()),
            prompt: config.prompt,
            project_id: config.project_id,
            place: config.place,
            subdir: config.subdir,
            on_host: config.on_host,
            headless: config.headless == Some(true),
            regular: config.headless == Some(false),
        }
    }
}

/// What the scheduler does, as the CLI ([`crate::cli`]) and the worker ask it.
pub enum Command {
    Add(ScheduleArgs),
    /// Replaces the configuration, never the enabled or recovery state.
    Update(ScheduleArgs),
    List,
    History {
        id: Option<String>,
    },
    Remove {
        id: String,
    },
    /// Acknowledging a recovery never retries the old occurrence.
    Enable {
        id: String,
        acknowledge_uncertain: bool,
    },
    Disable {
        id: String,
    },
    /// The singleton scheduler, in the foreground.
    Run {
        startup_id: Option<String>,
    },
    Start,
    Stop,
    Status,
    /// Evaluates due one-offs and only the current UTC cron minute.
    Tick,
    RunNow {
        id: String,
    },
}

pub(crate) fn print_json(value: &impl Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

pub fn command(agents: &dyn Agents, socket: Option<PathBuf>, command: Command) -> Result<()> {
    let socket = absolute(&agents.resolve_socket(socket)?)?;
    if let Command::Run { startup_id } = command {
        vendetta_protocol_rt::exit_on_panic();
        return serve(agents, &socket, startup_id);
    }
    let command = match command {
        Command::Add(mut args) => {
            own_conversation(agents, &mut args)?;
            Command::Add(args)
        }
        command => command,
    };
    print_json(&request(agents, &socket, command)?)
}

/// The scheduler of the calling thread's state, until `schedule stop`; `schedule
/// run` is it as its own process, which any panic ends.
pub fn serve(agents: &dyn Agents, socket: &Path, startup_id: Option<String>) -> Result<()> {
    run(agents, &Paths::new()?, socket, startup_id)
}

/// `schedule add` naming no conversation, run by an agent: that agent's own,
/// in its folder and project unless it names others.
pub(crate) fn own_conversation(agents: &dyn Agents, args: &mut ScheduleArgs) -> Result<()> {
    if args.new || args.reuse || args.reuse_from.is_some() || args.session_id.is_some() {
        return Ok(());
    }
    let caller = agents.caller()?.context(
        "Name the conversation: --new, --reuse, or --session-id; with none, only an agent schedules its own",
    )?;
    if let Some(provider) = &args.provider {
        ensure!(
            *provider == caller.provider,
            "You run {}, not {provider}: drop --provider, or name --session-id",
            caller.provider
        );
    }
    args.provider = Some(caller.provider);
    args.session_id = Some(caller.session_id);
    if args.session_file.is_none() {
        args.session_file = caller.session_file;
    }
    if args.project_id.is_none() {
        args.cwd.get_or_insert(caller.cwd);
        args.tmux_session.get_or_insert(caller.project);
    }
    Ok(())
}

/// Shared native command API; never writes to stdout. Foreground Run is CLI-only.
pub fn request(agents: &dyn Agents, socket: &Path, command: Command) -> Result<serde_json::Value> {
    let socket = absolute(socket)?;
    let paths = Paths::new()?;
    request_at(agents, &paths, &socket, command, None)
}

/// Execute only if the owner-confirmed configuration is still current under lock.
pub fn request_confirmed(
    agents: &dyn Agents,
    socket: &Path,
    command: Command,
    expected: &Schedule,
) -> Result<serde_json::Value> {
    let socket = absolute(socket)?;
    let paths = Paths::new()?;
    request_at(agents, &paths, &socket, command, Some(expected))
}

pub(crate) fn request_at(
    agents: &dyn Agents,
    paths: &Paths,
    socket: &Path,
    command: Command,
    expected: Option<&Schedule>,
) -> Result<serde_json::Value> {
    let managed_id = match &command {
        Command::Add(ScheduleArgs { id, .. })
        | Command::Update(ScheduleArgs { id, .. })
        | Command::Remove { id }
        | Command::Enable { id, .. }
        | Command::Disable { id }
        | Command::RunNow { id } => Some(id),
        _ => None,
    };
    if let Some(id) = managed_id {
        let file = paths
            .state()?
            .records
            .iter()
            .any(|record| record.schedule.id == *id && record.schedule.source.is_some());
        ensure!(
            !(matches!(&command, Command::Add(_)) && id.starts_with(SCHEDULE_PREFIX)),
            "Schedule IDs starting with {} belong to project files",
            SCHEDULE_PREFIX
        );
        ensure!(
            !file || !matches!(&command, Command::Update(_) | Command::Remove { .. }),
            "read_only: this schedule comes from its project's vendetta.toml; edit the file to change or remove it (pausing and running it now still work)"
        );
        let plugin = paths
            .state()?
            .records
            .into_iter()
            .find(|record| record.schedule.id == *id)
            .and_then(|record| record.schedule.plugin);
        if let Some(plugin) = plugin {
            ensure!(
                !matches!(&command, Command::Update(_)),
                "read_only: the {plugin} plugin keeps this schedule; pausing, running it now, and deleting it still work"
            );
        }
    }
    if let Some(expected) = expected {
        let id = match &command {
            Command::Update(ScheduleArgs { id, .. })
            | Command::Remove { id }
            | Command::Enable { id, .. }
            | Command::Disable { id }
            | Command::RunNow { id } => id,
            _ => bail!("This command does not accept a schedule confirmation"),
        };
        ensure!(
            *id == expected.id,
            "Confirmation names a different schedule"
        );
    }
    match command {
        Command::Start => start(agents, paths, socket),
        Command::Stop => stop(paths),
        Command::Run { .. } => bail!("Foreground Run is CLI-only"),
        Command::Tick => Ok(serde_json::to_value(execute(
            agents,
            &|schedule| agents.dispatch(socket, schedule, &|| ()),
            paths,
            crate::dispatch::DispatchOptions {
                explicit: None,
                trigger: None,
                now: Utc::now().timestamp(),
                expected: None,
                evaluate_cron: true,
            },
        )?)?),
        Command::RunNow { id } => Ok(serde_json::to_value(execute(
            agents,
            &|schedule| agents.dispatch(socket, schedule, &|| ()),
            paths,
            crate::dispatch::DispatchOptions {
                explicit: Some(&id),
                trigger: None,
                now: Utc::now().timestamp(),
                expected,
                evaluate_cron: true,
            },
        )?)?),
        Command::Status => {
            let worker: Option<Worker> = paths.load("worker.json")?;
            let running = worker_running(paths, worker.as_ref())?;
            let now = Utc::now();
            // When each schedule next runs and its cron in words, for display.
            let schedules = paths
                .state()?
                .records
                .into_iter()
                .map(|record| StatusRecord {
                    next_run: next_run(&record, now)
                        .map(|at| at.to_rfc3339_opts(SecondsFormat::Secs, true)),
                    description: record.schedule.cron.as_deref().and_then(describe_cron),
                    record,
                })
                .collect();
            Ok(serde_json::to_value(Status {
                running,
                worker,
                schedules,
                now: now.to_rfc3339_opts(SecondsFormat::Secs, true),
                local_now: now
                    .with_timezone(&Local)
                    .to_rfc3339_opts(SecondsFormat::Secs, false),
            })?)
        }
        command => {
            let _lock = paths.lock("state.lock")?;
            let mut state = paths.state()?;
            let before = state.records.clone();
            check_expected(&state, expected)?;
            let update = matches!(&command, Command::Update(_));
            match command {
                Command::Add(args) | Command::Update(args) => {
                    let ScheduleArgs {
                        id,
                        cron,
                        at,
                        on_demand,
                        timezone,
                        provider,
                        session_id,
                        new,
                        reuse,
                        reuse_from,
                        session_file,
                        cwd,
                        tmux_session,
                        prompt,
                        project_id,
                        place,
                        subdir,
                        on_host,
                        headless,
                        regular,
                    } = args;
                    let headless = match (headless, regular) {
                        (true, false) => Some(true),
                        (false, true) => Some(false),
                        (false, false) => None,
                        (true, true) => bail!("Choose --headless or --regular, not both"),
                    };
                    // A conversation to reuse from implies reusing.
                    let from = reuse_from
                        .as_deref()
                        .map(|key| {
                            conversation_of(key).context(
                                "--reuse-from takes a conversation key, as vendetta agent list shows them",
                            )
                        })
                        .transpose()?;
                    let reuse = reuse || from.is_some();
                    ensure!(
                        u8::from(cron.is_some()) + u8::from(at.is_some()) + u8::from(on_demand)
                            == 1,
                        "Choose exactly one of --cron, --at, and --on-demand"
                    );
                    ensure!(
                        u8::from(new) + u8::from(reuse) + u8::from(session_id.is_some()) == 1,
                        "Choose exactly one of --new, --reuse, and --session-id"
                    );
                    // An existing conversation belongs to one provider; only a
                    // fresh conversation may take the configured default.
                    let provider = match (provider, from) {
                        (Some(provider), Some((named, _))) => {
                            ensure!(
                                provider == named,
                                "--reuse-from names a {named} conversation, not {provider}"
                            );
                            provider
                        }
                        (Some(provider), None) => provider,
                        (None, Some((named, _))) => named.to_owned(),
                        (None, None) => {
                            ensure!(
                                session_id.is_none(),
                                "Provider is required for an existing conversation"
                            );
                            agents.default_provider()?
                        }
                    };
                    let existing = state.records.iter().position(|r| r.schedule.id == id);
                    if update {
                        ensure!(existing.is_some(), "Schedule ID not found");
                    } else {
                        ensure!(existing.is_none(), "Schedule ID already exists");
                        ensure!(
                            state
                                .records
                                .iter()
                                .filter(|r| r.schedule.plugin.is_none())
                                .count()
                                < MAX_SCHEDULES,
                            "Schedule limit reached"
                        );
                    }
                    // One naming a project has its folder found as it runs.
                    let placement = project_id.map(|project_id| Placement {
                        project_id,
                        place,
                        subdir,
                        on_host,
                    });
                    ensure!(
                        placement.is_none() || (cwd.is_none() && tmux_session.is_none()),
                        "A schedule names its project or its folder and tmux session, not both"
                    );
                    let cwd = match (&placement, cwd) {
                        (Some(_), _) => String::new(),
                        (None, cwd) => {
                            let cwd = cwd.context("--cwd or --project is required")?;
                            fs::canonicalize(&cwd)
                                .ok()
                                .filter(|resolved| resolved.is_dir())
                                .with_context(|| {
                                    format!("{} is not an existing folder", cwd.display())
                                })?
                                .to_str()
                                .context("Working directory must be UTF-8")?
                                .to_owned()
                        }
                    };
                    let tmux_session = match &placement {
                        Some(_) => String::new(),
                        None => tmux_session.context("--tmux-session or --project is required")?,
                    };
                    let session_file = session_file
                        .map(|file| {
                            absolute(Path::new(&file))
                                .map(|path| path.to_string_lossy().into_owned())
                        })
                        .transpose()?;
                    let schedule = Schedule {
                        id,
                        cron,
                        at: at.as_deref().map(normalize_given_at).transpose()?,
                        timezone,
                        enabled: existing.is_none_or(|index| state.records[index].schedule.enabled),
                        provider,
                        session_id,
                        session_file,
                        reuse,
                        cwd,
                        tmux_session,
                        prompt,
                        master: false,
                        guard: None,
                        source: None,
                        plugin: None,
                        headless,
                        placement,
                    };
                    validate_new(agents, &schedule)?;
                    known_harness(agents, &schedule)?;
                    if let Some(place) = schedule
                        .placement
                        .as_ref()
                        .and_then(|placement| placement.place.as_deref())
                    {
                        agents.check_place(place, &schedule.provider)?;
                    }
                    validate_changed_at(
                        &schedule,
                        existing.map(|index| &state.records[index].schedule),
                        Utc::now().timestamp(),
                    )?;
                    if let Some(index) = existing {
                        let previous = &state.records[index];
                        ensure!(
                            !previous.recovery_needed
                                || (previous.schedule.provider == schedule.provider
                                    && previous.schedule.session_id == schedule.session_id
                                    && previous.schedule.session_file == schedule.session_file
                                    && previous.schedule.reuse == schedule.reuse
                                    && previous.schedule.cwd == schedule.cwd
                                    && previous.schedule.tmux_session == schedule.tmux_session
                                    && previous.schedule.headless == schedule.headless
                                    && previous.schedule.placement == schedule.placement),
                            "Reconcile and enable --acknowledge-uncertain before changing an uncertain schedule target; only timing and prompt may be edited"
                        );
                        ensure!(
                            !previous.recovery_needed || from.is_none(),
                            "Reconcile and enable --acknowledge-uncertain before choosing another conversation"
                        );
                        // A remembered conversation stays while the schedule
                        // still reuses one with its provider and folder.
                        let keep = schedule.reuse
                            && previous.schedule.reuse
                            && previous.schedule.provider == schedule.provider
                            && previous.schedule.cwd == schedule.cwd
                            && previous.schedule.placement == schedule.placement;
                        // Replace configuration only: never clear claims, history,
                        // disabled state or uncertainty as a side effect of editing.
                        let record = &mut state.records[index];
                        record.schedule = schedule.clone();
                        if !keep {
                            record.conversation = None;
                        }
                    } else {
                        state.records.push(Record {
                            schedule: schedule.clone(),
                            created_minute: Utc::now().timestamp().div_euclid(60),
                            last_claimed_minute: None,
                            last_claimed_at: None,
                            last_outcome: None,
                            recovery_needed: false,
                            conversation: None,
                            target: None,
                        });
                    }
                    let index = state
                        .records
                        .iter()
                        .position(|record| record.schedule.id == schedule.id)
                        .context("Schedule ID not found")?;
                    let now_ms = Utc::now().timestamp_millis();
                    if let Some((_, session)) = from {
                        let hint = agents.session_file_of(&schedule.provider, session);
                        let found = agents.reusable(
                            &schedule,
                            session,
                            hint.as_deref().map(Path::new),
                        )?
                            .context(
                                "That conversation cannot be reused: it was deleted, its transcript is gone, or it ran in another folder",
                            )?;
                        state.records[index].conversation = Some(found_conversation(
                            &schedule.provider,
                            session,
                            found,
                            now_ms,
                        ));
                    } else if schedule.reuse && state.records[index].conversation.is_none() {
                        state.records[index].conversation = seed(agents, &state.history, &schedule);
                    }
                    store(agents, paths, &before, &mut state)?;
                    Ok(serde_json::to_value(Saved {
                        conversation: state.records[index].conversation.clone(),
                        schedule,
                    })?)
                }
                Command::List => Ok(serde_json::to_value(&state.records)?),
                Command::History { id } => {
                    if let Some(id) = &id {
                        validate_id(id)?;
                    }
                    Ok(serde_json::to_value(
                        state
                            .history
                            .iter()
                            .filter(|event| id.as_ref().is_none_or(|id| event.id == *id))
                            .collect::<Vec<_>>(),
                    )?)
                }
                Command::Remove { id } => {
                    let index = find(&state, &id)?;
                    state.records.remove(index);
                    store(agents, paths, &before, &mut state)?;
                    Ok(serde_json::to_value(Removed { removed: id })?)
                }
                Command::Enable {
                    id,
                    acknowledge_uncertain,
                } => {
                    let index = find(&state, &id)?;
                    ensure!(
                        !state.records[index].recovery_needed || acknowledge_uncertain,
                        "Delivery may be uncertain; reconcile the agent, then enable --acknowledge-uncertain"
                    );
                    let record = &state.records[index];
                    let completed = record
                        .schedule
                        .at
                        .as_ref()
                        .is_some_and(|at| record.last_claimed_at.as_ref() == Some(at));
                    ensure!(
                        !completed || (record.recovery_needed && acknowledge_uncertain),
                        "One-time schedule is completed; update to a distinct future timestamp before enabling"
                    );
                    state.records[index].schedule.enabled = !completed;
                    state.records[index].recovery_needed = false;
                    // Acknowledgement never replays the occurrence, including
                    // one that was due in this same minute.
                    state.records[index].last_claimed_minute =
                        Some(Utc::now().timestamp().div_euclid(60));
                    store(agents, paths, &before, &mut state)?;
                    Ok(serde_json::to_value(&state.records[index])?)
                }
                Command::Disable { id } => {
                    let index = find(&state, &id)?;
                    state.records[index].schedule.enabled = false;
                    store(agents, paths, &before, &mut state)?;
                    Ok(serde_json::to_value(&state.records[index])?)
                }
                _ => unreachable!(),
            }
        }
    }
}
