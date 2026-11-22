//! What the apps manage without a terminal (docs/protocol.md, "Instances",
//! "Container projects", "Jobs"): the admin's instances, each person's
//! container projects and machines, and, for the admin, another person's,
//! carried out by that person's own worker over the link. Slow steps are
//! jobs that run the same CLI commands a terminal would.

pub mod jobs;

use crate::control::methods::Control;
use crate::people::machines::container::{CREATE_STEPS, REMOVE_STEPS, Source};
use anyhow::{Context, Result, bail, ensure};
use jobs::Kind;
use serde_json::{Value, json};
use std::{ffi::OsString, time::Duration};
use vendetta_protocol::Event;

const ADD_STEPS: [&str; 8] = [
    "record", "units", "folder", "worker", "serve", "ready", "image", "master",
];
const UPDATE_STEPS: [&str; 5] = ["image", "units", "folder", "restart", "machines"];
const INSTANCE_REMOVE_STEPS: [&str; 7] = [
    "removing", "serve", "machines", "worker", "targets", "folder", "forget",
];
const QUICK: Duration = Duration::from_secs(120);
const SLOW: Duration = Duration::from_secs(2 * 60 * 60);

const METHODS: &[&str] = &[
    "jobs",
    "instances",
    "instance_add",
    "instance_pair",
    "instance_update",
    "share_items",
    "share_picker",
    "instance_share_item",
    "instance_reload",
    "instance_remove_plan",
    "instance_remove",
    "instance_rename",
    "people_add",
    "people_connect",
    "people_rename",
    "people_master",
    "people_update",
    "people_remove_plan",
    "people_remove",
    "container_projects",
    "container_project_create",
    "container_project_finish",
    "container_project_remove_plan",
    "container_project_remove",
    "machine_start",
    "machine_stop",
    "machine_recreate",
    "machine_fetch",
    "machine_update",
];

/// Starts the worker's jobs, which tell its subscribers each step.
pub(crate) fn start(publish: Box<dyn Fn(&Event) + Send + Sync>) {
    jobs::start(publish);
    // A create the last worker's end cut off is finished, not left half made.
    let _ = std::thread::Builder::new()
        .name("resume-creates".into())
        .spawn(resume_cut_off);
}

fn publish(event: Event) {
    if let Some(peers) = crate::people::peers::peers() {
        (peers.context.publish)(&event);
    }
}

/// Whether this worker's person is the admin: no `[person]`.
pub(crate) fn is_admin() -> bool {
    match crate::people::peers::peers() {
        Some(peers) => peers.directory().me.admin,
        None => {
            crate::people::peers::identity::directory(&vendetta_protocol::state_directory(), None)
                .is_ok_and(|directory| directory.me.admin)
        }
    }
}

/// The owner (`crate::control::owner`) and supervised plugins.
fn require_owner(control: &mut Control, name: &str) -> Result<()> {
    control.require_owner_or_worker(name)
}

pub(crate) fn require_admin(name: &str) -> Result<()> {
    ensure!(
        is_admin(),
        "admin_only: {name} is the admin's, who added the people"
    );
    Ok(())
}

fn text<'a>(args: &'a Value, field: &str) -> Result<&'a str> {
    args[field]
        .as_str()
        .with_context(|| format!("{field} is required"))
}

fn instance_name(args: &Value) -> Result<&str> {
    let name = text(args, "name")?;
    ensure!(
        crate::people::instances::valid_name(name),
        "An instance name is a lowercase Linux user name: a letter, then letters, digits, - or _"
    );
    Ok(name)
}

fn machine_name(args: &Value) -> Result<&str> {
    let name = text(args, "name")?;
    ensure!(
        vendetta_protocol::valid_machine_name(name),
        "Not a machine name: {name}"
    );
    Ok(name)
}

/// Routes one call, or `None` for the rest of the worker.
pub(crate) fn route(control: &mut Control, name: &str, args: &Value) -> Result<Option<Value>> {
    if !METHODS.contains(&name) {
        return Ok(None);
    }
    ensure!(
        std::env::var_os(crate::people::machines::INSIDE_ENV).is_none(),
        "machine_unsupported: {name} is the host's, never a machine's"
    );
    if let Some(person) = args.get("person").filter(|value| !value.is_null()) {
        let person = person.as_str().context("person names a person")?.to_owned();
        return remote(control, name, &person, args).map(Some);
    }
    let result = match name {
        // Host agents too: a job says what it does and how far, nothing secret.
        "jobs" => Ok(json!({ "jobs": jobs::list() })),
        "instances" => {
            require_owner(control, name)?;
            require_admin(name)?;
            instances()
        }
        "people_add" => {
            require_owner(control, name)?;
            require_admin(name)?;
            instance_add(args)
        }
        "people_connect" => {
            require_owner(control, name)?;
            require_admin(name)?;
            crate::people::sharing::overview::connect(text(args, "name")?)
        }
        "people_update" => {
            require_owner(control, name)?;
            require_admin(name)?;
            instance_update(args)
        }
        "people_master" => {
            require_owner(control, name)?;
            require_admin(name)?;
            let person = instance_name(args)?;
            let on = args["on"].as_bool().context("on is required")?;
            let job = share_capability(person, "master", on)?;
            Ok(json!({ "job": job }))
        }
        "people_remove" => {
            require_owner(control, name)?;
            require_admin(name)?;
            instance_remove(args)
        }
        "instance_add" => {
            require_owner(control, name)?;
            require_admin(name)?;
            instance_add(args)
        }
        "instance_pair" => {
            require_owner(control, name)?;
            require_admin(name)?;
            instance_pair(args)
        }
        "instance_update" => {
            require_owner(control, name)?;
            require_admin(name)?;
            instance_update(args)
        }
        // The admin's skills and MCP servers, one by one: names and states.
        "share_items" => {
            require_owner(control, name)?;
            require_admin(name)?;
            Ok(crate::claude_proxy::shared_tools::listing())
        }
        // One person's picker (or the admin's container projects'): each
        // skill and server with its state and switch, which the Claude
        // proxy's plugin draws on the People screen.
        "share_picker" => {
            require_owner(control, name)?;
            require_admin(name)?;
            let person = args["name"]
                .as_str()
                .context("share_picker names a person")?;
            ensure!(
                person == crate::claude_proxy::shared_tools::MACHINES
                    || crate::people::instances::valid_name(person),
                "share_picker names a person or {}",
                crate::claude_proxy::shared_tools::MACHINES
            );
            Ok(crate::claude_proxy::shared_tools::provider(person))
        }
        "instance_share_item" => {
            require_owner(control, name)?;
            require_admin(name)?;
            let result = crate::claude_proxy::shared_tools::share_call(args)?;
            publish(Event::ProxyTargets);
            publish(Event::People);
            if args["reload"].as_bool() == Some(true) {
                let person = args["name"].as_str().unwrap_or_default();
                // Everyone's: each person is asked; one unreachable does not stop the rest.
                let people: Vec<String> = if args["everyone"].as_bool() == Some(true) {
                    crate::people::instances::list_rows()?
                        .iter()
                        .filter_map(|row| row["name"].as_str().map(str::to_owned))
                        .collect()
                } else {
                    vec![person.to_owned()]
                };
                let reloads: Vec<Value> = people
                    .iter()
                    .map(|person| {
                        reload(person).unwrap_or_else(
                            |error| json!({"name": person, "error": format!("{error:#}")}),
                        )
                    })
                    .collect();
                let mut result = result;
                result["reloads"] = json!(reloads);
                return Ok(Some(result));
            }
            Ok(result)
        }
        "instance_reload" => {
            require_owner(control, name)?;
            require_admin(name)?;
            let person = text(args, "name")?;
            ensure!(
                person == crate::claude_proxy::shared_tools::MACHINES
                    || crate::people::instances::valid_name(person),
                "name is a person or {}",
                crate::claude_proxy::shared_tools::MACHINES
            );
            reload(person)
        }
        "instance_remove_plan" | "people_remove_plan" => {
            require_owner(control, name)?;
            require_admin(name)?;
            let name = instance_name(args)?;
            let plan = jobs::run_now(
                &jobs::vendetta(&["instance", "remove", name, "--plan"]),
                QUICK,
            )?;
            Ok(serde_json::from_str(&plan).context("The removal plan")?)
        }
        "instance_remove" => {
            require_owner(control, name)?;
            require_admin(name)?;
            instance_remove(args)
        }
        "instance_rename" | "people_rename" => {
            require_owner(control, name)?;
            require_admin(name)?;
            let instance = instance_name(args)?;
            let display = text(args, "display_name")?;
            jobs::run_now(
                &jobs::vendetta(&["instance", "rename", instance, display]),
                QUICK,
            )?;
            if let Some(peers) = crate::people::peers::peers() {
                peers.reload();
            }
            Ok(json!({"name": instance, "display_name": display}))
        }
        "container_projects" => {
            let machines = control.call_local("list_machines", json!({}))?;
            crate::people::machines::container::listing(&machines, args["with_kept"] == true)
        }
        "container_project_create" => project_create(args),
        "container_project_finish" => {
            let name = machine_name(args)?;
            let (source, memory) = crate::people::machines::container::recorded_source(name)?;
            create_job(source, false, false, memory)
        }
        "container_project_remove_plan" => {
            require_owner(control, name)?;
            let name = machine_name(args)?;
            let delete_folder = args["delete_folder"].as_bool().unwrap_or(false);
            let removal = crate::people::machines::container::removal(
                crate::agents::master_start::config_path().map(ToOwned::to_owned),
                name,
                delete_folder,
            )?;
            Ok(json!({"plan": removal.plan, "lines": removal.lines,
                "warnings": removal.warnings, "folder": removal.folder,
                "folder_optional": removal.folder_optional,
                "delete_folder": removal.delete_folder}))
        }
        "container_project_remove" => {
            require_owner(control, name)?;
            project_remove(control, args)
        }
        "machine_recreate" => {
            let name = machine_name(args)?.to_owned();
            unfinished(&name)?;
            let stop = args["stop"].as_bool().unwrap_or(false);
            // Said before any job, in the apps' words: they confirm and send `stop`.
            ensure!(
                stop || !crate::people::machines::container::running(
                    crate::agents::master_start::config_path().map(ToOwned::to_owned),
                    &name
                )?,
                "machine_busy: {name} is running. Recreating it stops it first, which ends its agents."
            );
            let mut argv = vec!["machine", "recreate", "--"];
            argv.push(&name);
            if stop {
                argv.insert(2, "--stop");
            }
            let job = jobs::begin(Kind::MachineRecreate, None, &name, &["recreate"])?;
            jobs::run(&job.id, jobs::vendetta(&argv), SLOW, |_| {
                publish(Event::Machines);
                None
            })?;
            Ok(json!({ "job": job }))
        }
        "machine_start" | "machine_stop" | "machine_fetch" | "machine_update" => {
            let machine = machine_name(args)?;
            unfinished(machine)?;
            let verb = name.trim_start_matches("machine_");
            let mut argv = vec!["machine", verb, "--", machine];
            if verb == "update"
                && let Some(reference) = args["ref"].as_str()
            {
                argv.push(reference);
            }
            let said = jobs::run_now(&jobs::vendetta(&argv), QUICK)?;
            publish(Event::Machines);
            Ok(json!({"name": machine, "said": said.trim()}))
        }
        _ => unreachable!(),
    };
    result.map(Some)
}

/// Asks a person's Vendetta (or each of the admin's machines) to reload the
/// Claude sessions that predate what is shared with them now. Each reloads
/// once idle; nothing working, asking, or awaiting approval is interrupted.
fn reload(person: &str) -> Result<Value> {
    // The plugin delivers at its next pass; the reload usually finds it there,
    // and a machine that finds nothing yet takes a delivery that comes soon after.
    std::thread::sleep(Duration::from_millis(1500));
    if person == crate::claude_proxy::shared_tools::MACHINES {
        crate::people::machines::link::links().context("No machines")?;
        let from = crate::people::peers::peers().map(|peers| peers.directory().me.display_name);
        // As a person's host asks theirs: the host then follows each machine's notes.
        let mut said = crate::claude_proxy::shared_reload::request(from.as_deref())?;
        said["name"] = json!(person);
        return Ok(said);
    }
    let peers =
        crate::people::peers::peers().context("peer_unreachable: people are unavailable")?;
    let link = linked(&peers, person)?;
    let from = peers.directory().me.display_name.clone();
    let said = link.call(
        &peers,
        "reload_sessions",
        json!({"from": from}),
        Duration::from_secs(30),
    )?;
    Ok(json!({"name": person, "sessions": said["sessions"], "unreachable": said["unreachable"]}))
}

fn instances() -> Result<Value> {
    let peers = crate::people::peers::peers();
    let mut rows = crate::people::instances::list_rows()?;
    for row in &mut rows {
        let name = row["name"].as_str().unwrap_or_default().to_owned();
        let link = peers.as_ref().and_then(|peers| peers.links.get(&name));
        let (state, projects) = match (&peers, &link) {
            (Some(peers), Some(link))
                if link.state() == crate::people::peers::link::State::Linked =>
            {
                match link.call(peers, "projects", json!({}), Duration::from_secs(20)) {
                    Ok(listed) => ("linked", listed["projects"].clone()),
                    Err(_) => ("unreachable", json!([])),
                }
            }
            _ => ("unreachable", json!([])),
        };
        let map = row.as_object_mut().context("A registry row")?;
        let web = map.get("web").cloned().unwrap_or_default();
        map.insert("web_url".into(), web);
        map.insert("worker_running".into(), json!(map["worker"] == "running"));
        map.insert("endpoint_up".into(), json!(map["endpoint"] == "up"));
        map.insert("link".into(), json!(state));
        map.insert("projects".into(), projects);
    }
    Ok(json!({"instances": rows}))
}

fn instance_add(args: &Value) -> Result<Value> {
    let name = instance_name(args)?.to_owned();
    let display = args["display_name"].as_str();
    if let Some(display) = display {
        ensure!(
            vendetta_protocol::sharing::valid_display_name(display),
            "A display name is 1 to 40 characters with no quote, newline, or control character"
        );
    }
    let ready = crate::people::instances::list_rows()?
        .iter()
        .any(|row| row["name"] == name.as_str() && row["state"] == "ready");
    ensure!(!ready, "exists: {name} is already a person here");
    let port = match args.get("port").filter(|value| !value.is_null()) {
        Some(port) => Some(
            port.as_u64()
                .and_then(|port| u16::try_from(port).ok())
                .filter(|port| *port >= 1024)
                .context("port is a number from 1024")?
                .to_string(),
        ),
        None => None,
    };
    let mut argv = vec!["instance", "add", "--no-pair"];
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
        let web = crate::people::instances::list_rows()
            .ok()?
            .into_iter()
            .find(|row| row["name"] == added.as_str())?["web"]
            .clone();
        // The code to hand over comes with Done: their Vendetta is linked
        // first, so the apps never show the new person unreachable.
        let connect = first_pairing(&added)
            .map(|paired| crate::people::sharing::overview::connect_answer(&paired));
        Some(json!({"name": added, "web_url": web, "connect": connect}))
    })?;
    Ok(json!({ "job": job }))
}

fn instance_update(args: &Value) -> Result<Value> {
    let name = match args.get("name").filter(|value| !value.is_null()) {
        Some(_) => Some(instance_name(args)?.to_owned()),
        None => None,
    };
    let mut argv = vec!["instance", "update"];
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
    Ok(json!({ "job": job }))
}

/// Turns one of the admin's capabilities on or off for a person: the same
/// `instance update NAME --FLAG proxy|own` a terminal runs, as a job.
/// Turns one of the admin's capabilities on or off for a person, as
/// `instance update` does, in a job titled with what it switches. The People
/// page's switches (`crate::people::connections`) start it; the job is returned at once.
pub(super) fn share_capability(name: &str, capability: &str, on: bool) -> Result<jobs::Job> {
    use crate::people::instances::registry::Capability;
    ensure!(crate::people::instances::valid_name(name), "No such person");
    require_admin("share")?;
    let capability = Capability::parse(capability)
        .with_context(|| format!("unknown_capability: {capability} is not one people take"))?;
    let name = name.to_owned();
    let (display, _) = crate::people::instances::given(&name)?
        .with_context(|| format!("{name} is not a person Vendetta added"))?;
    let argv = [
        "instance",
        "update",
        capability.flag(),
        capability.value(on),
        "--",
        name.as_str(),
    ];
    let mut job = jobs::begin(Kind::PeopleUpdate, None, &name, &UPDATE_STEPS)?;
    let title = format!(
        "Turning {} {} for {display}",
        capability.shown().0,
        if on { "on" } else { "off" }
    );
    jobs::update(&job.id, |job| job.title = Some(title.clone()));
    job.title = Some(title);
    jobs::run(&job.id, jobs::vendetta(&argv), SLOW, |_| {
        publish(Event::People);
        None
    })?;
    Ok(job)
}

fn instance_remove(args: &Value) -> Result<Value> {
    let plan = text(args, "plan")?;
    let (name, _) = plan.split_once(':').context("Not a removal plan")?;
    ensure!(
        crate::people::instances::valid_name(name),
        "Not a removal plan"
    );
    let argv = jobs::vendetta(&[
        "instance",
        "remove",
        "--confirm",
        name,
        "--expect",
        plan,
        "--",
        name,
    ]);
    let job = jobs::begin(Kind::PeopleRemove, None, name, &INSTANCE_REMOVE_STEPS)?;
    jobs::run(&job.id, argv, SLOW, |_| {
        if let Some(peers) = crate::people::peers::peers() {
            peers.reload();
        }
        None
    })?;
    Ok(json!({ "job": job }))
}

/// The request a link or app sends, as the CLI's source.
fn source(args: &Value) -> Result<Source> {
    let from = &args["from"];
    if let Some(folder) = from["existing"].as_str() {
        return Ok(Source::Existing(folder.into()));
    }
    if let Some(name) = from["new"].as_str() {
        return Ok(Source::New(name.to_owned()));
    }
    if let Some(url) = from["clone"].as_str() {
        return Ok(Source::Clone {
            url: url.to_owned(),
            name: from["name"]
                .as_str()
                .or(args["name"].as_str())
                .map(str::to_owned),
        });
    }
    bail!("from is {{existing: folder}}, {{new: name}}, or {{clone: url, name?}}")
}

fn project_create(args: &Value) -> Result<Value> {
    let source = source(args)?;
    let make_git = args["make_git"].as_bool().unwrap_or(false);
    let remote = args["remote"].as_bool().unwrap_or(false);
    let memory = args["memory"].as_str().map(str::to_owned);
    create_job(source, make_git, remote, memory)
}

/// A recorded project whose machine was never made: its machine actions
/// are refused, in the apps' words, before anything runs.
fn unfinished(name: &str) -> Result<()> {
    let config = crate::agents::master_start::config_path().map(ToOwned::to_owned);
    let recorded = crate::people::machines::projects::read(&vendetta_protocol::state_directory())?
        .contains_key(name);
    ensure!(
        !recorded || crate::people::machines::container::made(config, name)?,
        "{name} was never finished: finish creating it, or remove it"
    );
    Ok(())
}

/// Finishes each create a restart cut off, once, as its own job; a create
/// that failed on its own waits for the person's Retry.
fn resume_cut_off() {
    let config = crate::agents::master_start::config_path().map(ToOwned::to_owned);
    for name in crate::people::machines::container::cut_off(config) {
        // A create still running, outside the worker that started it, is not cut off.
        if create_running(&name) {
            continue;
        }
        let resumed = crate::people::machines::container::recorded_source(&name)
            .and_then(|(source, memory)| create_job(source, false, false, memory));
        if let Err(error) = resumed {
            eprintln!("Could not finish creating {name}: {error:#}");
        }
    }
}

/// Whether a `vendetta machine project add` for `name` runs now.
fn create_running(name: &str) -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    entries.flatten().any(|entry| {
        let Ok(argv) = std::fs::read(entry.path().join("cmdline")) else {
            return false;
        };
        let words: Vec<&[u8]> = argv.split(|byte| *byte == 0).collect();
        words
            .windows(2)
            .any(|pair| pair == [b"project".as_slice(), b"add".as_slice()])
            && words.contains(&name.as_bytes())
    })
}

fn create_job(
    source: Source,
    make_git: bool,
    remote: bool,
    memory: Option<String>,
) -> Result<Value> {
    // Checked now, so the app hears `not_git` before any job.
    let plan = crate::people::machines::container::resolve(
        crate::agents::master_start::config_path().map(ToOwned::to_owned),
        source.clone(),
        make_git,
        memory.clone(),
        remote,
    )?;
    let mut argv: Vec<OsString> = jobs::vendetta(&["machine", "project", "add"]);
    match &source {
        Source::Existing(folder) => {
            argv.push("--existing".into());
            argv.push(folder.into());
        }
        Source::New(name) => {
            argv.push("--new".into());
            argv.push("--".into());
            argv.push(name.into());
        }
        Source::Clone { url, .. } => {
            argv.push(format!("--clone={url}").into());
            argv.push("--".into());
            argv.push(plan.name.clone().into());
        }
    }
    let flags: Vec<OsString> = [
        make_git.then(|| "--make-git".to_owned()),
        remote.then(|| "--remote".to_owned()),
        memory.map(|memory| format!("--memory={memory}")),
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
    jobs::run(&job.id, argv, SLOW, move |ok| {
        publish(Event::Machines);
        publish(Event::Agents);
        ok.then(|| json!({"name": name}))
    })?;
    Ok(json!({ "job": job }))
}

fn project_remove(control: &mut Control, args: &Value) -> Result<Value> {
    let plan = text(args, "plan")?;
    let (name, delete_folder) = crate::people::machines::container::parse_plan(plan)?;
    // The conversations the owner confirmed: the plan lists them, so it
    // still being the same plan means they are the same ones.
    let config = crate::agents::master_start::config_path().map(ToOwned::to_owned);
    let current =
        crate::people::machines::container::removal(config.clone(), &name, delete_folder)?;
    ensure!(
        current.plan == plan,
        "The plan changed: look at it again before removing {name}"
    );
    let machine = crate::people::machines::cli::Machines::load(config)?.machine(&name)?;
    let server = control.server_key()?;
    let deletions = crate::people::machines::container::conversations(&machine, false)
        .into_iter()
        .map(|entry| crate::agents::deletion::exited(&server, entry))
        .collect::<Result<Vec<_>>>()?;
    let hosts = control.hosts().clone();
    let mut argv = vec![
        "machine",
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
        // With the machine gone its conversations end as a confirmed manual
        // deletion: their chats and topics, each judged afresh, never replayed.
        if removed {
            // Its agents leave every listing first: a plugin never deletes a
            // chat whose agent still lists, and never retries one.
            if let Some(links) = crate::people::machines::link::links() {
                let deadline = std::time::Instant::now() + Duration::from_secs(20);
                while links.get(&machine.name).is_some() && std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(200));
                }
                publish(Event::Agents);
            }
            for deletion in &deletions {
                if let Err(error) =
                    crate::agents::deletion::carry_out(deletion, &hosts, std::process::id())
                {
                    eprintln!(
                        "Removing {}: a conversation stays: {error:#}",
                        deletion.entries[0].0.title
                    );
                }
            }
            let _ = std::fs::remove_file(machine.history_cache());
        }
        for event in [
            Event::Shares,
            Event::Machines,
            Event::Agents,
            Event::History,
        ] {
            publish(event);
        }
        None
    })?;
    Ok(json!({ "job": job }))
}

/// A pairing code of this person's app, for the admin to hand over.
pub(super) fn pair_here() -> Result<Value> {
    let file = crate::agents::master_start::config_path();
    let config = crate::config::Config::load(file.map(Into::into))?;
    let argv: Vec<OsString> = crate::plugins::pairing(&config, file, true)?
        .into_iter()
        .map(Into::into)
        .collect();
    let said = jobs::run_now(&argv, QUICK)?;
    serde_json::from_str(said.trim()).context("The pairing code")
}

fn instance_pair(args: &Value) -> Result<Value> {
    let name = instance_name(args)?;
    let peers =
        crate::people::peers::peers().context("peer_unreachable: people are unavailable")?;
    let link = linked(&peers, name)?;
    link.call(&peers, "pair", json!({}), QUICK)
}

/// How long an added person's Vendetta has to link before their job ends
/// without a pairing code; the apps then offer a new one.
const FIRST_LINK: Duration = Duration::from_secs(60);

/// A new person's first pairing code, once their Vendetta links; none if it
/// does not in time.
fn first_pairing(name: &str) -> Option<Value> {
    let peers = crate::people::peers::peers()?;
    let deadline = std::time::Instant::now() + FIRST_LINK;
    loop {
        if let Some(link) = peers.links.get(name) {
            if link.state() == crate::people::peers::link::State::Linked {
                return link.call(&peers, "pair", json!({}), QUICK).ok();
            }
            link.retry_now();
        }
        if std::time::Instant::now() >= deadline {
            return None;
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

/// The admin's call carried out in `instance`'s Vendetta, by its worker.
fn remote(control: &mut Control, name: &str, instance: &str, args: &Value) -> Result<Value> {
    ensure!(
        name.starts_with("container_project") || name.starts_with("machine_"),
        "{name} takes no person"
    );
    require_admin(name)?;
    if matches!(
        name,
        "container_project_remove_plan" | "container_project_remove"
    ) {
        require_owner(control, name)?;
    }
    let peers =
        crate::people::peers::peers().context("peer_unreachable: people are unavailable")?;
    let link = linked(&peers, instance)?;
    let mut forwarded = args.clone();
    if let Some(map) = forwarded.as_object_mut() {
        map.remove("person");
    }
    let result = link.call(&peers, name, forwarded, QUICK)?;
    // A job there is followed here, so the admin's apps see its steps.
    if let Some(job) = result.get("job") {
        let job: RemoteJob = serde_json::from_value(job.clone()).context("Their job")?;
        let kind = match name {
            "container_project_create" => Kind::ProjectCreate,
            "container_project_remove" => Kind::ProjectRemove,
            _ => Kind::MachineRecreate,
        };
        let steps: Vec<&str> = job.steps.iter().map(String::as_str).collect();
        let local = jobs::begin(kind, Some(instance), &job.target, &steps)?;
        follow(local.id.clone(), job.id, instance.to_owned());
        return Ok(json!({ "job": local }));
    }
    Ok(result)
}

#[derive(serde::Deserialize)]
struct RemoteJob {
    id: String,
    target: String,
    steps: Vec<String>,
}

/// Mirrors a job in another person's worker until it ends.
fn follow(local: String, theirs: String, instance: String) {
    let spawned = std::thread::Builder::new()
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
                    .and_then(|link| link.call(&peers, "jobs", json!({}), Duration::from_secs(20)));
                let found = listed.ok().and_then(|listed| {
                    listed["jobs"]
                        .as_array()?
                        .iter()
                        .find(|job| job["id"] == theirs.as_str())
                        .cloned()
                });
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
                let state = job["state"].as_str().unwrap_or("running").to_owned();
                jobs::update(&local, |mine| {
                    mine.step = job["step"].as_str().map(str::to_owned);
                    mine.error = job["error"].as_str().map(str::to_owned);
                    mine.result = job.get("result").filter(|r| !r.is_null()).cloned();
                    mine.state = match state.as_str() {
                        "done" => jobs::State::Done,
                        "failed" => jobs::State::Failed,
                        _ => jobs::State::Running,
                    };
                });
                if state != "running" {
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
        assert_eq!(
            source(&json!({"from": {"existing": "/home/a/p"}})).unwrap(),
            Source::Existing("/home/a/p".into())
        );
        assert_eq!(
            source(&json!({"from": {"new": "g"}})).unwrap(),
            Source::New("g".into())
        );
        assert_eq!(
            source(&json!({"from": {"clone": "file:///r/g", "name": "h"}})).unwrap(),
            Source::Clone {
                url: "file:///r/g".into(),
                name: Some("h".into())
            }
        );
        assert!(source(&json!({"from": {"shell": "rm -rf"}})).is_err());
    }
}
