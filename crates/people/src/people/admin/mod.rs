//! What the apps manage without a terminal (docs/protocol.md, "People",
//! "Sandbox projects", "Jobs"): the admin's people, each person's
//! sandbox projects and sandboxes, and, for the admin, another person's,
//! carried out by that person's own worker over the link. Slow steps are
//! jobs that run the same CLI commands a terminal would.

pub mod jobs;

use crate::people::handle::Handle;
use crate::people::sandboxes::container::{CREATE_STEPS, Placement, REMOVE_STEPS, Source};
use anyhow::{Context, Result, bail, ensure};
use jobs::Kind;
use serde_json::{Value, json};
use std::{ffi::OsString, time::Duration};
use vendetta_protocol::Event;
use vendetta_protocol::rpc::people as wire;

const ADD_STEPS: [&str; 8] = [
    "record", "units", "folder", "worker", "serve", "ready", "image", "master",
];
const UPDATE_STEPS: [&str; 5] = ["image", "units", "folder", "restart", "sandboxes"];
const PEOPLE_REMOVE_STEPS: [&str; 7] = [
    "removing",
    "serve",
    "sandboxes",
    "worker",
    "targets",
    "folder",
    "forget",
];
const QUICK: Duration = Duration::from_secs(120);
const SLOW: Duration = Duration::from_secs(2 * 60 * 60);

const METHODS: &[&str] = &[
    "jobs",
    "people_add",
    "people_connect",
    "people_rename",
    "people_master",
    "people_update",
    "people_remove_plan",
    "people_remove",
    "sandbox_projects",
    "sandbox_project_create",
    "sandbox_project_finish",
    "sandbox_project_remove_plan",
    "sandbox_project_remove",
    "sandbox_start",
    "sandbox_stop",
    "sandbox_recreate",
    "sandbox_fetch",
    "sandbox_update",
    "sandboxes_update_all",
];

/// Whether this area answers `method`.
pub fn serves(method: &str) -> bool {
    METHODS.contains(&method)
}

/// Starts the worker's jobs, which tell its subscribers each step.
pub fn start(publish: Box<dyn Fn(&Event) + Send + Sync>) {
    jobs::start(publish);
    crate::people::sandboxes::updates::watch();
    // A create the last worker's end cut off is finished, not left half made.
    let _ = vendetta_instance::Builder::new()
        .name("resume-creates".into())
        .spawn(resume_cut_off);
}

pub(crate) fn publish(event: Event) {
    if let Some(peers) = crate::people::peers::peers() {
        (peers.context.publish)(&event);
    }
}

/// Whether this worker's person is the admin: no `[person]`.
pub(crate) fn is_admin() -> bool {
    match crate::people::peers::peers() {
        Some(peers) => peers.directory().me.admin,
        None => crate::people::peers::identity::directory(
            &vendetta_protocol_rt::state_directory(),
            None,
        )
        .is_ok_and(|directory| directory.me.admin),
    }
}

/// The owner (`vendetta_agents::agents::owner`) and supervised plugins.
fn require_owner(control: &mut dyn Handle, name: &str) -> Result<()> {
    control.require_owner_or_worker(name)
}

pub fn require_admin(name: &str) -> Result<()> {
    ensure!(
        is_admin(),
        "admin_only: {name} is the admin's, who added the people"
    );
    Ok(())
}

fn parse<T: serde::de::DeserializeOwned>(args: &Value) -> Result<T> {
    Ok(serde_json::from_value(args.clone())?)
}

fn answer(answer: impl serde::Serialize) -> Result<Value> {
    Ok(serde_json::to_value(answer)?)
}

fn person_name(name: &str) -> Result<&str> {
    ensure!(
        crate::people::members::valid_name(name),
        "A person's name is a lowercase Linux user name: a letter, then letters, digits, - or _"
    );
    Ok(name)
}

fn sandbox_name(name: &str) -> Result<&str> {
    ensure!(
        vendetta_protocol::valid_sandbox_name(name),
        "Not a sandbox name: {name}"
    );
    Ok(name)
}

/// Routes one call, or `None` for the rest of the worker.
pub fn route(control: &mut dyn Handle, name: &str, args: &Value) -> Result<Option<Value>> {
    if !METHODS.contains(&name) {
        return Ok(None);
    }
    ensure!(
        vendetta_instance::var_os(vendetta_base::settings::sandboxes::INSIDE_ENV).is_none(),
        "sandbox_unsupported: {name} is the host's, never a sandbox's"
    );
    // Another person's, carried out by their worker.
    macro_rules! elsewhere {
        ($args:ident) => {
            if let Some(person) = $args.person.take() {
                return remote(control, name, &person, &$args).map(Some);
            }
        };
    }
    let result = match name {
        // Host agents too: a job says what it does and how far, nothing secret.
        "jobs" => {
            let wire::Jobs { at } = parse(args)?;
            if let Some(at) = at {
                // Another worker's, for the owner following a host's job there.
                control.require_owner(name)?;
                return crate::hosts::elsewhere(&at, name, args.clone()).map(Some);
            }
            answer(wire::JobList { jobs: jobs::list() })
        }
        // People are systemd units: refused on a Mac before a job starts.
        "people_add" | "people_update" | "people_master" | "people_remove_plan"
        | "people_remove"
            if cfg!(target_os = "macos")
                && vendetta_instance::var_os("VENDETTA_INSTANCE_BIN").is_none() =>
        {
            anyhow::bail!("{}", crate::people::members::system::UNSUPPORTED)
        }
        // The admin's host agents too, as `vendetta people` in a terminal.
        "people_add" => {
            let args: wire::PeopleAdd = parse(args)?;
            require_admin(name)?;
            people_add(args)
        }
        "people_connect" => {
            let args: wire::PeopleConnect = parse(args)?;
            require_admin(name)?;
            answer(crate::people::sharing::overview::connect(person_name(
                &args.name,
            )?)?)
        }
        "people_update" => {
            let args: wire::PeopleUpdate = parse(args)?;
            require_admin(name)?;
            people_update(args)
        }
        "people_master" => {
            let args: wire::PeopleMaster = parse(args)?;
            require_admin(name)?;
            let job = master_job(person_name(&args.name)?, args.on)?;
            answer(wire::JobStarted { job })
        }
        "people_remove_plan" => {
            let args: wire::PeopleRemovePlan = parse(args)?;
            require_admin(name)?;
            let name = person_name(&args.name)?;
            let plan = jobs::run_now(
                &jobs::vendetta(&["people", "remove", name, "--plan"]),
                QUICK,
            )?;
            let plan: wire::RemovalPlan =
                serde_json::from_str(&plan).context("The removal plan")?;
            answer(plan)
        }
        "people_remove" => {
            let args: wire::PeopleRemove = parse(args)?;
            require_admin(name)?;
            people_remove(&args.plan)
        }
        "people_rename" => {
            let args: wire::PeopleRename = parse(args)?;
            require_admin(name)?;
            let person = person_name(&args.name)?;
            crate::people::members::rename_here(person, &args.display_name)?;
            // What everyone's lists call them now: their login name beside a namesake.
            let shown = crate::people::peers::peers().and_then(|peers| {
                peers.reload();
                let directory = peers.directory();
                Some(directory.by_name(person)?.display_name.clone())
            });
            publish(Event::Sharing);
            answer(wire::Renamed {
                display_name: shown.unwrap_or(args.display_name),
                name: args.name,
            })
        }
        "sandbox_projects" => {
            let mut args: wire::SandboxProjects = parse(args)?;
            elsewhere!(args);
            let sandboxes: wire::SandboxList =
                serde_json::from_value(control.call_local("list_sandboxes", json!({}))?)
                    .context("The sandboxes")?;
            answer(crate::people::sandboxes::container::listing(&sandboxes)?)
        }
        "sandbox_project_create" => {
            let mut args: wire::SandboxProjectCreate = parse(args)?;
            elsewhere!(args);
            project_create(args)
        }
        "sandbox_project_finish" => {
            let mut args: wire::SandboxProjectFinish = parse(args)?;
            elsewhere!(args);
            let name = sandbox_name(&args.name)?;
            let (source, placement) = crate::people::sandboxes::container::recorded_source(name)?;
            started(create_job(source, false, false, placement))
        }
        "sandbox_project_remove_plan" => {
            let mut args: wire::SandboxProjectRemovePlan = parse(args)?;
            elsewhere!(args);
            require_owner(control, name)?;
            let name = sandbox_name(&args.name)?;
            let removal = crate::people::sandboxes::container::removal(
                vendetta_base::config::running().map(ToOwned::to_owned),
                name,
                args.delete_folder,
            )?;
            answer(wire::ProjectRemovalPlan {
                plan: removal.plan,
                lines: removal.lines,
                warnings: removal.warnings,
                folder: removal.folder.to_string_lossy().into_owned(),
                folder_optional: removal.folder_optional,
                delete_folder: removal.delete_folder,
            })
        }
        "sandbox_project_remove" => {
            let mut args: wire::SandboxProjectRemove = parse(args)?;
            elsewhere!(args);
            require_owner(control, name)?;
            project_remove(control, &args.plan)
        }
        "sandbox_recreate" => {
            let mut args: wire::SandboxRecreate = parse(args)?;
            elsewhere!(args);
            let name = sandbox_name(&args.name)?.to_owned();
            unfinished(&name)?;
            // Said before any job, in the apps' words: they confirm and send `stop`.
            ensure!(
                args.stop
                    || !crate::people::sandboxes::container::running(
                        vendetta_base::config::running().map(ToOwned::to_owned),
                        &name
                    )?,
                "sandbox_busy: {name} is running. Recreating it stops it first, which ends its agents."
            );
            let mut argv = vec!["sandbox", "recreate", "--"];
            argv.push(&name);
            if args.stop {
                argv.insert(2, "--stop");
            }
            let job = jobs::begin(Kind::SandboxRecreate, None, &name, &["recreate"])?;
            jobs::run(&job.id, jobs::vendetta(&argv), SLOW, |_| {
                publish(Event::Sandboxes);
                None
            })?;
            answer(wire::JobStarted { job })
        }
        "sandboxes_update_all" => {
            let wire::SandboxesUpdateAll {} = parse(args)?;
            // What the worker starts itself on an install whose sandboxes are
            // behind, now: an update starts it once healthy, from no terminal.
            control.require_not_agent(name)?;
            started(update_all())
        }
        "sandbox_start" => {
            let mut args: wire::SandboxStart = parse(args)?;
            elsewhere!(args);
            sandbox_action(name, &args.name, None)
        }
        "sandbox_stop" => {
            let mut args: wire::SandboxStop = parse(args)?;
            elsewhere!(args);
            sandbox_action(name, &args.name, None)
        }
        "sandbox_fetch" => {
            let mut args: wire::SandboxFetch = parse(args)?;
            elsewhere!(args);
            sandbox_action(name, &args.name, None)
        }
        "sandbox_update" => {
            let mut args: wire::SandboxUpdate = parse(args)?;
            elsewhere!(args);
            sandbox_action(name, &args.name, args.reference.as_deref())
        }
        _ => unreachable!(),
    };
    result.map(Some)
}

fn started(job: Result<jobs::Job>) -> Result<Value> {
    answer(wire::JobStarted { job: job? })
}

/// `sandbox start`, `stop`, `fetch`, or `update` (to `reference`), at once.
fn sandbox_action(method: &str, sandbox: &str, reference: Option<&str>) -> Result<Value> {
    let sandbox = sandbox_name(sandbox)?;
    unfinished(sandbox)?;
    let verb = method.trim_start_matches("sandbox_");
    let mut argv = vec!["sandbox", verb, "--", sandbox];
    if verb == "update"
        && let Some(reference) = reference
    {
        argv.push(reference);
    }
    let said = jobs::run_now(&jobs::vendetta(&argv), QUICK)?;
    publish(Event::Sandboxes);
    answer(wire::SandboxSaid {
        name: sandbox.to_owned(),
        said: said.trim().to_owned(),
    })
}

/// Moves every sandbox onto this install's image as one job
/// (`sandbox update-all`), or returns the one already doing it.
pub(crate) fn update_all() -> Result<jobs::Job> {
    if let Some(job) = jobs::list()
        .into_iter()
        .find(|job| job.kind == Kind::SandboxesUpdate && job.state == jobs::State::Running)
    {
        return Ok(job);
    }
    let job = jobs::begin(
        Kind::SandboxesUpdate,
        None,
        "all",
        &crate::people::sandboxes::updates::STEPS,
    )?;
    jobs::run(
        &job.id,
        jobs::vendetta(&["sandbox", "update-all", "--run"]),
        SLOW,
        |_| {
            publish(Event::Sandboxes);
            None
        },
    )?;
    Ok(job)
}

fn people_add(args: wire::PeopleAdd) -> Result<Value> {
    let name = person_name(&args.name)?.to_owned();
    let display = args.display_name.as_deref();
    if let Some(display) = display {
        ensure!(
            vendetta_protocol::sharing::valid_display_name(display),
            "A display name is 1 to 40 characters with no quote, newline, or control character"
        );
    }
    let ready =
        crate::people::members::registry::Store::peek(&vendetta_protocol_rt::state_directory())?
            .get(&name)
            .is_some_and(|person| person.state == crate::people::members::registry::State::Ready);
    ensure!(!ready, "exists: {name} is already a person here");
    let port = match args.port {
        Some(port) => {
            ensure!(port >= 1024, "port is a number from 1024");
            Some(port.to_string())
        }
        None => None,
    };
    let mut argv = vec!["people", "add", "--no-pair"];
    if let Some(display) = display {
        argv.extend(["--display-name", display]);
    }
    if let Some(port) = &port {
        argv.extend(["--port", port.as_str()]);
    }
    argv.extend(["--", &name]);
    let job = jobs::begin(Kind::PeopleAdd, None, &name, &ADD_STEPS)?;
    let added = name.clone();
    jobs::run(&job.id, jobs::vendetta(&argv), SLOW, move |ok| {
        if let Some(peers) = crate::people::peers::peers() {
            peers.reload();
        }
        if !ok {
            return None;
        }
        // How to connect comes with Done: their Vendetta is linked first,
        // so the apps never show the new person unreachable.
        let connect = first_link(&added)
            .then(|| crate::people::sharing::overview::connect(&added).ok())
            .flatten();
        Some(jobs::JobResult::Added {
            name: added,
            connect,
        })
    })?;
    answer(wire::JobStarted { job })
}

fn people_update(args: wire::PeopleUpdate) -> Result<Value> {
    let name = match &args.name {
        Some(name) => Some(person_name(name)?.to_owned()),
        None => None,
    };
    let mut argv = vec!["people", "update"];
    if let Some(name) = &name {
        argv.extend(["--", name.as_str()]);
    }
    let job = jobs::begin(
        Kind::PeopleUpdate,
        None,
        name.as_deref().unwrap_or("all"),
        &UPDATE_STEPS,
    )?;
    jobs::run(&job.id, jobs::vendetta(&argv), SLOW, |_| {
        publish(Event::People);
        None
    })?;
    answer(wire::JobStarted { job })
}

/// Turns a person's own Master on or off, as `people update NAME --master`
/// does, in a job titled with what it does; returned at once.
fn master_job(name: &str, on: bool) -> Result<jobs::Job> {
    let name = name.to_owned();
    let display =
        crate::people::members::registry::Store::peek(&vendetta_protocol_rt::state_directory())?
            .get(&name)
            .map(|person| person.display_name.clone().unwrap_or_else(|| name.clone()))
            .with_context(|| format!("sharing_unknown: {name} is not a person Vendetta added"))?;
    let argv = [
        "people",
        "update",
        "--master",
        if on { "on" } else { "off" },
        "--",
        name.as_str(),
    ];
    let mut job = jobs::begin(Kind::PeopleUpdate, None, &name, &UPDATE_STEPS)?;
    let title = format!(
        "Turning {display}'s Master {}",
        if on { "on" } else { "off" }
    );
    jobs::update(&job.id, |job| job.title = Some(title.clone()));
    job.title = Some(title);
    jobs::run(&job.id, jobs::vendetta(&argv), SLOW, |_| {
        publish(Event::People);
        publish(Event::Sharing);
        None
    })?;
    Ok(job)
}

fn people_remove(plan: &str) -> Result<Value> {
    let (name, _) = plan.split_once(':').context("Not a removal plan")?;
    ensure!(
        crate::people::members::valid_name(name),
        "Not a removal plan"
    );
    let argv = jobs::vendetta(&[
        "people",
        "remove",
        "--confirm",
        name,
        "--expect",
        plan,
        "--",
        name,
    ]);
    let job = jobs::begin(Kind::PeopleRemove, None, name, &PEOPLE_REMOVE_STEPS)?;
    jobs::run(&job.id, argv, SLOW, |_| {
        if let Some(peers) = crate::people::peers::peers() {
            peers.reload();
        }
        None
    })?;
    answer(wire::JobStarted { job })
}

/// The request a link or app sends, as the CLI's source.
fn source(args: &wire::SandboxProjectCreate) -> Result<Source> {
    let from = &args.from;
    if let Some(folder) = &from.existing {
        return Ok(Source::Existing(folder.into()));
    }
    if let Some(name) = &from.new {
        return Ok(Source::New(name.clone()));
    }
    if let Some(url) = &from.clone {
        return Ok(Source::Clone {
            url: url.clone(),
            name: from.name.clone().or(args.name.clone()),
        });
    }
    bail!("from is {{existing: folder}}, {{new: name}}, or {{clone: url, name?}}")
}

fn project_create(args: wire::SandboxProjectCreate) -> Result<Value> {
    let source = source(&args)?;
    let placement = Placement {
        memory: args.size.memory.or(args.memory),
        on_host: args.on_host,
        runtime: args.runtime,
        cpus: args.size.cpus,
        disk: args.size.disk,
    };
    started(create_job(source, args.make_git, args.remote, placement))
}

/// A recorded project whose sandbox was never made: its sandbox actions
/// are refused, in the apps' words, before anything runs.
fn unfinished(name: &str) -> Result<()> {
    let config = vendetta_base::config::running().map(ToOwned::to_owned);
    let recorded =
        crate::people::sandboxes::projects::read(&vendetta_protocol_rt::state_directory())?
            .contains_key(name);
    ensure!(
        !recorded || crate::people::sandboxes::container::made(config, name)?,
        "{name} was never finished: finish creating it, or remove it"
    );
    Ok(())
}

/// Finishes each create a restart cut off, once, as its own job; a create
/// that failed on its own waits for the person's Retry.
fn resume_cut_off() {
    for name in crate::people::sandboxes::container::cut_off() {
        // A create still running, outside the worker that started it, is not cut off.
        if create_running(&name) {
            continue;
        }
        let resumed = crate::people::sandboxes::container::recorded_source(&name)
            .and_then(|(source, placement)| create_job(source, false, false, placement));
        if let Err(error) = resumed {
            eprintln!("Could not finish creating {name}: {error:#}");
        }
    }
}

/// Whether a `vendetta sandbox project add` for `name` runs now.
fn create_running(name: &str) -> bool {
    vendetta_protocol_rt::process::table()
        .into_keys()
        .any(|pid| {
            let Some(argv) = vendetta_protocol_rt::process::command_line(pid) else {
                return false;
            };
            let words: Vec<&[u8]> = argv.split(|byte| *byte == 0).collect();
            words
                .windows(2)
                .any(|pair| pair == [b"project".as_slice(), b"add".as_slice()])
                && words.contains(&name.as_bytes())
        })
}

/// A project's own container, cloned from `url` and named `name`, as a job:
/// what a launch on a container place it has none on starts.
/// A sandbox project cloned from `url`, on `on_host` or this host, as
/// a job.
pub fn clone_container(
    url: &str,
    name: &str,
    on_host: Option<String>,
    limit: Duration,
) -> Result<Value> {
    let source = Source::Clone {
        url: url.into(),
        name: Some(name.into()),
    };
    let placement = Placement {
        on_host,
        ..Placement::default()
    };
    Ok(serde_json::to_value(create_job_for(
        source, false, false, placement, limit,
    )?)?)
}

fn create_job(
    source: Source,
    make_git: bool,
    remote: bool,
    placement: Placement,
) -> Result<jobs::Job> {
    create_job_for(source, make_git, remote, placement, SLOW)
}

/// `sandbox project add`'s arguments for `source`, the project named `name`,
/// and what it reads from its stdin: a clone's URL, which may have a login.
fn source_arguments(source: &Source, name: &str) -> (Vec<OsString>, Option<String>) {
    match source {
        Source::Existing(folder) => (vec!["--existing".into(), folder.into()], None),
        Source::New(name) => (vec!["--new".into(), "--".into(), name.into()], None),
        Source::Clone { url, .. } => (
            vec!["--clone=-".into(), "--".into(), name.into()],
            Some(url.clone()),
        ),
    }
}

fn create_job_for(
    source: Source,
    make_git: bool,
    remote: bool,
    placement: Placement,
    limit: Duration,
) -> Result<jobs::Job> {
    // Checked now, so the app hears `not_git`, an unknown host, or a VM
    // runtime that cannot run here before any job.
    let plan = crate::people::sandboxes::container::resolve(
        vendetta_base::config::running().map(ToOwned::to_owned),
        source.clone(),
        make_git,
        remote,
        placement.clone(),
    )?;
    let Placement {
        memory,
        on_host,
        runtime,
        cpus,
        disk,
    } = placement;
    let mut argv: Vec<OsString> = jobs::vendetta(&["sandbox", "project", "add"]);
    let (from, input) = source_arguments(&source, &plan.name);
    argv.extend(from);
    let flags: Vec<OsString> = [
        make_git.then(|| "--make-git".to_owned()),
        remote.then(|| "--remote".to_owned()),
        memory.map(|memory| format!("--memory={memory}")),
        on_host.map(|on_host| format!("--host={on_host}")),
        runtime.map(|runtime| format!("--runtime={runtime}")),
        cpus.map(|cpus| format!("--cpus={cpus}")),
        disk.map(|disk| format!("--disk={disk}")),
    ]
    .into_iter()
    .flatten()
    .map(OsString::from)
    .collect();
    // Flags go before the `--` that ends them.
    let at = argv
        .iter()
        .position(|argument| argument == "--")
        .unwrap_or(argv.len());
    for (offset, flag) in flags.into_iter().enumerate() {
        argv.insert(at + offset, flag);
    }
    let job = jobs::begin(Kind::ProjectCreate, None, &plan.name, &CREATE_STEPS)?;
    let name = plan.name.clone();
    jobs::run_reading(&job.id, argv, input, limit, move |ok| {
        publish(Event::Sandboxes);
        publish(Event::Agents);
        ok.then_some(jobs::JobResult::Made(wire::Made { name }))
    })?;
    Ok(job)
}

fn project_remove(control: &mut dyn Handle, plan: &str) -> Result<Value> {
    let (name, delete_folder) = crate::people::sandboxes::container::parse_plan(plan)?;
    // The conversations the owner confirmed: the plan lists them, so it
    // still being the same plan means they are the same ones.
    let config = vendetta_base::config::running().map(ToOwned::to_owned);
    let current =
        crate::people::sandboxes::container::removal(config.clone(), &name, delete_folder)?;
    ensure!(
        current.plan == plan,
        "The plan changed: look at it again before removing {name}"
    );
    let sandbox = crate::people::sandboxes::cli::Sandboxes::load(config)?.sandbox(&name)?;
    let server = control.server_key()?;
    let deletions = crate::people::sandboxes::container::conversations(&sandbox, false)
        .into_iter()
        .map(|entry| vendetta_agents::agents::deletion::exited(&server, entry))
        .collect::<Result<Vec<_>>>()?;
    let terminals = control.terminals().clone();
    let mut argv = vec![
        "sandbox",
        "project",
        "remove",
        "--confirm",
        &name,
        "--expect",
        plan,
    ];
    if delete_folder {
        argv.push("--delete-folder");
    }
    argv.extend(["--", &name]);
    let job = jobs::begin(Kind::ProjectRemove, None, &name, &REMOVE_STEPS)?;
    jobs::run(&job.id, jobs::vendetta(&argv), SLOW, move |removed| {
        // With the sandbox gone its conversations end as a confirmed manual
        // deletion: their chats and topics, each judged afresh, never replayed.
        if removed {
            // Its agents leave every listing first: a plugin never deletes a
            // chat whose agent still lists, and never retries one.
            if let Some(links) = crate::people::sandboxes::link::links() {
                let deadline = std::time::Instant::now() + Duration::from_secs(20);
                while links.get(&sandbox.name).is_some() && std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(200));
                }
                publish(Event::Agents);
            }
            for deletion in &deletions {
                if let Err(error) = vendetta_agents::agents::deletion::carry_out(
                    deletion,
                    &terminals,
                    std::process::id(),
                ) {
                    eprintln!(
                        "Removing {}: a conversation stays: {error:#}",
                        deletion.entries[0].0.title
                    );
                }
            }
            let _ = std::fs::remove_file(sandbox.history_cache());
        }
        for event in [
            Event::Shares,
            Event::Sandboxes,
            Event::Agents,
            Event::History,
        ] {
            publish(event);
        }
        None
    })?;
    answer(wire::JobStarted { job })
}

/// A pairing code of this person's app, for the admin to hand over.
pub(super) fn pair_here() -> Result<Value> {
    let file = vendetta_base::config::running();
    let config = vendetta_base::config::Config::load(file.map(Into::into))?;
    let argv: Vec<OsString> = vendetta_plugins::pairing(&config.plugins, file, true)?
        .into_iter()
        .map(Into::into)
        .collect();
    let said = jobs::run_now(&argv, QUICK)?;
    serde_json::from_str(said.trim()).context("The pairing code")
}

/// How long an added person's Vendetta has to link before their job ends
/// without a way to connect; `vendetta people connect` then gives one.
const FIRST_LINK: Duration = Duration::from_secs(60);

/// Whether a new person's Vendetta links in time.
fn first_link(name: &str) -> bool {
    let Some(peers) = crate::people::peers::peers() else {
        return false;
    };
    let deadline = std::time::Instant::now() + FIRST_LINK;
    loop {
        if let Some(link) = peers.links.get(name) {
            if link.state() == crate::people::peers::link::State::Linked {
                return true;
            }
            link.retry_now();
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn linked(
    peers: &crate::people::peers::Peers,
    person: &str,
) -> Result<std::sync::Arc<crate::people::peers::link::Link>> {
    let link = peers
        .links
        .get(person)
        .with_context(|| format!("peer_unreachable: nobody called {person}"))?;
    ensure!(
        link.state() == crate::people::peers::link::State::Linked,
        "peer_unreachable: {person}'s Vendetta cannot be reached right now"
    );
    Ok(link)
}

/// The admin's call carried out in `instance`'s Vendetta, by its worker,
/// whose answer is this one's.
fn remote(
    control: &mut dyn Handle,
    name: &str,
    instance: &str,
    args: &impl serde::Serialize,
) -> Result<Value> {
    ensure!(
        name.starts_with("sandbox_project") || name.starts_with("sandbox_"),
        "{name} takes no person"
    );
    require_admin(name)?;
    if matches!(
        name,
        "sandbox_project_remove_plan" | "sandbox_project_remove"
    ) {
        require_owner(control, name)?;
    }
    let peers =
        crate::people::peers::peers().context("peer_unreachable: people are unavailable")?;
    let link = linked(&peers, instance)?;
    let result = link.call(&peers, name, serde_json::to_value(args)?, QUICK)?;
    match name {
        "sandbox_projects" => {
            return answer(serde_json::from_value::<wire::SandboxProjectList>(result)?);
        }
        "sandbox_project_remove_plan" => {
            return answer(serde_json::from_value::<wire::ProjectRemovalPlan>(result)?);
        }
        "sandbox_start" | "sandbox_stop" | "sandbox_fetch" | "sandbox_update" => {
            return answer(serde_json::from_value::<wire::SandboxSaid>(result)?);
        }
        _ => {}
    }
    // A job there is followed here, so the admin's apps see its steps.
    let wire::JobStarted { job } = serde_json::from_value(result).context("Their job")?;
    let kind = match name {
        "sandbox_project_create" => Kind::ProjectCreate,
        "sandbox_project_remove" => Kind::ProjectRemove,
        _ => Kind::SandboxRecreate,
    };
    let steps: Vec<&str> = job.steps.iter().map(String::as_str).collect();
    let local = jobs::begin(kind, Some(instance), &job.target, &steps)?;
    follow(local.id.clone(), job.id, instance.to_owned());
    answer(wire::JobStarted { job: local })
}

/// Mirrors a job in another person's worker until it ends.
fn follow(local: String, theirs: String, instance: String) {
    let spawned = vendetta_instance::Builder::new()
        .name("job-follow".into())
        .spawn(move || {
            let deadline = std::time::Instant::now() + SLOW;
            let mut misses = 0;
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let Some(peers) = crate::people::peers::peers() else {
                    return jobs::fail(&local, "peer_unreachable: people are unavailable".into());
                };
                let listed = linked(&peers, &instance)
                    .and_then(|link| link.call(&peers, "jobs", json!({}), Duration::from_secs(20)))
                    .and_then(|listed| Ok(serde_json::from_value::<wire::JobList>(listed)?));
                let found = listed
                    .ok()
                    .and_then(|listed| listed.jobs.into_iter().find(|job| job.id == theirs));
                let Some(job) = found else {
                    misses += 1;
                    if misses >= 30 || std::time::Instant::now() > deadline {
                        return jobs::fail(
                            &local,
                            format!("peer_unreachable: {instance}'s job could not be followed"),
                        );
                    }
                    continue;
                };
                misses = 0;
                let state = job.state;
                jobs::update(&local, |mine| {
                    mine.step = job.step;
                    mine.error = job.error;
                    mine.result = job.result;
                    mine.state = state;
                });
                if state != jobs::State::Running {
                    return;
                }
            }
        });
    if spawned.is_err() {
        eprintln!("A job in another Vendetta is not followed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_name_what_a_project_comes_from() {
        let from = |from: Value| -> Result<Source> { source(&parse(&json!({ "from": from }))?) };
        assert_eq!(
            from(json!({"existing": "/home/a/p"})).unwrap(),
            Source::Existing("/home/a/p".into())
        );
        assert_eq!(from(json!({"new": "g"})).unwrap(), Source::New("g".into()));
        assert_eq!(
            from(json!({"clone": "file:///r/g", "name": "h"})).unwrap(),
            Source::Clone {
                url: "file:///r/g".into(),
                name: Some("h".into())
            }
        );
        // A clone's URL is read from stdin, never an argument.
        let url = "https://me:pw@h.dev/r";
        let (arguments, input) = source_arguments(&from(json!({ "clone": url })).unwrap(), "r");
        assert_eq!(arguments, ["--clone=-", "--", "r"]);
        assert_eq!(input.as_deref(), Some(url));
        assert!(from(json!({"shell": "rm -rf"})).is_err());
        assert!(from(json!({})).is_err());
    }
}
