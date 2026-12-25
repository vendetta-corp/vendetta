//! Hosts this worker makes, VMs and runs (`runs.rs`), each with a worker that
//! joins the owner's coordinator (docs/hosts.md; Forgejo #61, #62). They are a
//! host provisioner's (`vendetta-provision-KIND host`); the core
//! keeps their records (`made.rs`), runs each change as a job, and hands the
//! coordinator's single-use code to the provisioner's `create` only, on its
//! stdin, never an argv, a log, or a job's steps.

pub mod cli;
pub mod made;
pub mod runs;
pub mod vms;

use crate::people::admin::jobs::{self, Kind};
use anyhow::{Context as _, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_protocol::rpc::{
    hosts::{
        CoordinatorCancelInvite, CoordinatorInviteFor, CoordinatorProvisioned,
        CoordinatorRemoveProvisioned, HOST_BUSY, HOST_NEEDS_COORDINATOR, HostCreate, HostEntry,
        HostOptionList, Hosts, ProvisionedWorker, ProvisionedWorkers, RunKind,
    },
    people::{Job, JobResult, Made as JobMade},
};
use vendetta_provision::vm_settings::VmSettings;
use vendetta_provision::{
    Status,
    host::{Enroll, HOST_LOOPBACK, HostInfo, HostRequest, HostSpec},
};

pub(crate) const CREATE_STEPS: [&str; 5] = ["image", "disks", "boot", "enroll", "linked"];
const START_STEPS: [&str; 2] = ["start", "linked"];
const STOP_STEPS: [&str; 1] = ["stop"];
const UPDATE_STEPS: [&str; 4] = ["image", "stop", "update", "start"];
const DESTROY_STEPS: [&str; 3] = ["leave", "destroy", "forget"];
/// A run's machine could join again until it is ended.
const DESTROY_RUN_STEPS: [&str; 3] = ["destroy", "leave", "forget"];

/// Making a host's disks and starting it: a base made from the image the
/// first time takes the longest.
const CREATE_DEADLINE: Duration = Duration::from_secs(15 * 60);
/// Stopping one: the guest's own shutdown, then the VMM's.
const STOP_DEADLINE: Duration = Duration::from_secs(90);
/// How long a new host's worker has to join and link
/// (`VENDETTA_TEST_HOST_LINK_MS`).
const LINK_WAIT: Duration = Duration::from_secs(3 * 60);

vendetta_instance::instance_local! {
    /// The VM being made now: one at a time.
    static CREATING: Mutex<Option<String>> = Mutex::new(None);
}

vendetta_instance::instance_local! {
    /// Hosts being changed by a job now, by name.
    static BUSY: Mutex<Vec<String>> = Mutex::new(Vec::new());
}

fn test_ms(name: &str) -> Option<Duration> {
    vendetta_instance::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .map(Duration::from_millis)
}

/// A host's name: its VM's, its hostname, and its worker's, `a-z 0-9 -`.
pub fn valid_name(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && !name.ends_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

struct Context {
    config: vendetta_base::config::Config,
    state: PathBuf,
}

impl Context {
    fn load() -> Result<Self> {
        Ok(Self {
            config: vendetta_base::config::load_current()?,
            state: vendetta_protocol_rt::state_directory(),
        })
    }

    fn vms(&self) -> &VmSettings {
        &self.config.vms
    }
}

/// Only the admin makes hosts: a person's worker runs in the admin's account.
fn require_admin(name: &str) -> Result<()> {
    ensure!(
        !vendetta_base::settings::person::is_person(),
        "admin_only: {name}: a person's Vendetta makes no hosts"
    );
    Ok(())
}

/// This worker's id at its coordinator, refused while it has none or its
/// link is down.
fn coordinator() -> Result<String> {
    parent(
        vendetta_base::enrollment::worker_id(),
        vendetta_base::link::linked(),
    )
}

/// This worker's id as a host's parent: `enrolled`, while `linked`.
fn parent(enrolled: Option<String>, linked: bool) -> Result<String> {
    let id = enrolled.with_context(|| {
        format!(
            "{HOST_NEEDS_COORDINATOR}: a host's worker joins your coordinator, and this worker \
             has joined none: vendetta coordinator join URL CODE"
        )
    })?;
    ensure!(
        linked,
        "{HOST_NEEDS_COORDINATOR}: the coordinator cannot be reached now"
    );
    Ok(id)
}

/// The workers this one made, as the coordinator says; none while unlinked.
fn provisioned() -> Vec<ProvisionedWorker> {
    if !vendetta_base::link::linked() {
        return Vec::new();
    }
    ask_provisioned().unwrap_or_default()
}

fn ask_provisioned() -> Result<Vec<ProvisionedWorker>> {
    let asked = serde_json::to_value(CoordinatorProvisioned {})?;
    let answer = vendetta_base::link::coordinator_call("coordinator_provisioned", asked)?;
    Ok(serde_json::from_value::<ProvisionedWorkers>(answer)?.workers)
}

/// Removes worker `id`, one this worker made, from the coordinator.
fn leave(id: &str) -> Result<()> {
    vendetta_base::link::coordinator_call(
        "coordinator_remove_provisioned",
        serde_json::to_value(CoordinatorRemoveProvisioned { id: id.to_owned() })?,
    )
    .context("Removing its worker from the coordinator")?;
    Ok(())
}

/// `[coordinator] url`, as it is written.
fn coordinator_url(config: &vendetta_base::config::Config) -> Result<String> {
    config
        .coordinator
        .as_ref()
        .map(|coordinator| coordinator.url.clone())
        .with_context(|| format!("{HOST_NEEDS_COORDINATOR}: no [coordinator] url"))
}

/// The coordinator's single-use code for host `name`'s worker.
fn invite(name: &str, parent: &str, run: Option<RunKind>) -> Result<String> {
    let asked = serde_json::to_value(CoordinatorInviteFor {
        name: name.to_owned(),
        provisioned_by: parent.to_owned(),
        run,
    })?;
    let answer = vendetta_base::link::coordinator_call("coordinator_invite_for", asked)
        .context("The coordinator's invite")?;
    let invitation: vendetta_protocol::rpc::coordinator::Invitation =
        serde_json::from_value(answer)?;
    Ok(invitation.code)
}

/// Ends the code [`invite`] gave for host `name`, if any.
fn cancel_invite(name: &str) -> Result<()> {
    let asked = serde_json::to_value(CoordinatorCancelInvite { name: name.into() })?;
    vendetta_base::link::coordinator_call("coordinator_cancel_invite", asked)
        .context("Ending its invite at the coordinator")?;
    Ok(())
}

/// `host_options`.
pub fn options() -> Result<HostOptionList> {
    let context = Context::load()?;
    let person = vendetta_base::settings::person::is_person();
    let mut kinds = vms::kinds(context.vms());
    if person {
        for kind in &mut kinds {
            kind.available = false;
            kind.reason = Some("A person's Vendetta makes no hosts".into());
        }
    }
    Ok(HostOptionList {
        kinds,
        budget: vms::budget(context.vms()),
        can_enroll: !person
            && vendetta_base::enrollment::worker_id().is_some()
            && vendetta_base::link::linked(),
    })
}

/// What each kind's provisioner says of its hosts.
fn provisioner_hosts(
    context: &Context,
    kinds: &[&str],
) -> Vec<(String, Result<vendetta_provision::host::Hosts>)> {
    kinds
        .iter()
        .map(|kind| {
            let hosts = vms::driver(context.vms(), kind)
                .and_then(|driver| driver.host(HostRequest::Hosts, vms::QUICK));
            ((*kind).to_owned(), hosts)
        })
        .collect()
}

/// `host_list`.
pub fn list() -> Result<Hosts> {
    let context = Context::load()?;
    let records = made::read(&context.state)?;
    let kinds: std::collections::BTreeSet<&str> =
        records.values().map(|made| made.kind.as_str()).collect();
    let kinds: Vec<&str> = kinds.into_iter().collect();
    let found = provisioner_hosts(&context, &kinds);
    let workers = provisioned();
    let busy = BUSY.lock().unwrap().clone();
    let hosts = records
        .into_iter()
        .map(|(name, made)| {
            let info = found
                .iter()
                .find(|(kind, _)| *kind == made.kind)
                .and_then(|(_, hosts)| hosts.as_ref().ok())
                .and_then(|hosts| hosts.get(&name).cloned());
            entry(&name, &made, info.as_ref(), &workers, busy.contains(&name))
        })
        .collect();
    Ok(Hosts { hosts })
}

/// One host as `host_list` shows it.
fn entry(
    name: &str,
    made: &made::Made,
    info: Option<&HostInfo>,
    workers: &[ProvisionedWorker],
    changing: bool,
) -> HostEntry {
    let state = match (changing, info.map(|info| info.status)) {
        (true, _) => "busy",
        (_, Some(Status::Running)) => "running",
        (_, Some(Status::Stopped)) => "stopped",
        (_, Some(Status::Busy)) => "busy",
        (_, None) => "missing",
    };
    let worker = made
        .worker_id
        .as_ref()
        .and_then(|id| workers.iter().find(|worker| &worker.id == id));
    HostEntry {
        name: name.to_owned(),
        kind: made.kind.clone(),
        state: state.into(),
        cpus: info.map_or(made.cpus, |info| info.cpus),
        memory: info.map_or_else(
            || vendetta_provision::vm_settings::bytes(&made.memory).unwrap_or_default(),
            |info| info.memory,
        ),
        disk: info.map_or_else(
            || vendetta_provision::vm_settings::bytes(&made.disk).unwrap_or_default(),
            |info| info.disk,
        ),
        disk_used: info.map_or(0, |info| info.disk_used),
        worker_id: made.worker_id.clone(),
        linked: worker.is_some_and(|worker| worker.linked),
    }
}

/// A host's worker's config, written inside before its first start: its
/// agents in its user's default tmux server; Claude
/// from the coordinator's proxy, never a login of its own; a full VM host's
/// sandboxes in its rootless Podman, the only runtime its image has; a micro
/// VM host and a run have agents only.
pub(crate) fn guest_config(kind: &str, tags: &[String]) -> String {
    let mut config = String::from("[plugins.terminal-tmux]\n\n[claude]\nlogin = \"coordinator\"\n");
    if !tags.is_empty() {
        config.push_str(&format!(
            "\n[worker]\ntags = {}\n",
            serde_json::to_string(tags).unwrap_or_else(|_| "[]".into())
        ));
    }
    let runtime = if kind == "vm" { "podman" } else { "none" };
    config.push_str(&format!("\n[sandboxes]\nruntime = \"{runtime}\"\n"));
    config
}

/// A host's sizes: each given, else `[vms]`'s; checked.
fn sizes(
    vms: &VmSettings,
    size: &vendetta_protocol::rpc::hosts::VmSize,
) -> Result<(u32, String, String)> {
    let cpus = size.cpus.unwrap_or(vms.cpus);
    let memory = size.memory.clone().unwrap_or_else(|| vms.memory.clone());
    let disk = size.disk.clone().unwrap_or_else(|| vms.disk.clone());
    vendetta_base::settings::sandboxes::validate_size(
        "host",
        Some(cpus),
        Some(&memory),
        Some(&disk),
    )?;
    Ok((cpus, memory, disk))
}

/// A job run in this worker: `work` moves it through its steps; its error
/// fails it.
fn run_job(
    job: &Job,
    host: String,
    work: impl FnOnce(&dyn Fn(&str)) -> Result<Option<JobResult>> + Send + 'static,
) -> Result<()> {
    let id = job.id.clone();
    BUSY.lock().unwrap().push(host.clone());
    let spawned = vendetta_instance::Builder::new()
        .name("host-job".into())
        .spawn(move || {
            let step = |step: &str| {
                let step = step.to_owned();
                jobs::update(&id, |job| job.step = Some(step));
            };
            let result = work(&step);
            BUSY.lock().unwrap().retain(|name| *name != host);
            match result {
                Ok(result) => jobs::update(&id, |job| {
                    job.state = jobs::State::Done;
                    job.result = result;
                    job.step = job.steps.last().cloned();
                }),
                Err(error) => jobs::fail(&id, format!("{error:#}")),
            }
        });
    if let Err(error) = spawned {
        BUSY.lock().unwrap().retain(|name| *name != job.target);
        jobs::fail(&job.id, format!("{error:#}"));
    }
    Ok(())
}

/// The host image: the `host` target, as this install's sandbox images are got.
fn host_image(config: &vendetta_base::config::Config, kind: &str) -> Result<String> {
    crate::people::sandboxes::cli::host_image(config, kind)
}

/// `host_create`: checked now, then made as a job.
pub fn create(args: HostCreate) -> Result<Job> {
    require_admin("host_create")?;
    ensure!(
        valid_name(&args.name),
        "A host's name is 1 to 63 of a-z, 0-9, and '-', starting with a letter"
    );
    vendetta_base::settings::sandboxes::validate_tags("tags", &args.tags)?;
    ensure!(
        vms::KINDS.contains(&args.kind.as_str()),
        "A host is a vm or a microvm, not {}",
        args.kind
    );
    let context = Context::load()?;
    let (cpus, memory, disk) = sizes(context.vms(), &args.size)?;
    let parent = coordinator()?;
    ensure!(
        !made::read(&context.state)?.contains_key(&args.name),
        "There is a host {} already",
        args.name
    );
    {
        let mut creating = CREATING.lock().unwrap();
        if let Some(other) = creating.as_ref() {
            bail!("{HOST_BUSY}: {other} is being made: one host at a time");
        }
        *creating = Some(args.name.clone());
    }
    let begun = jobs::begin(Kind::HostCreate, None, &args.name, &CREATE_STEPS);
    let job = match begun {
        Ok(job) => job,
        Err(error) => {
            *CREATING.lock().unwrap() = None;
            return Err(error);
        }
    };
    let name = args.name.clone();
    let made = made::Made {
        kind: args.kind.clone(),
        cpus,
        memory,
        disk,
        tags: args.tags.clone(),
        worker_id: None,
        created_ms: vendetta_protocol::now_ms_i64(),
        ending: false,
    };
    run_job(&job, name.clone(), move |step| {
        let result = make(&context, &parent, &name, made, step);
        *CREATING.lock().unwrap() = None;
        result.map(|()| Some(JobResult::Made(JobMade { name })))
    })?;
    Ok(job)
}

fn parse_url(url: &str) -> Option<(&str, &str, Option<&str>, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(authority_end);
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
            (host, Some(port))
        }
        _ => (authority, None),
    };
    Some((scheme, host, port, path))
}

fn is_loopback_host(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|address| address.is_loopback())
}

/// Whether `[coordinator] url` listens on this host's IPv4 loopback.
fn coordinator_loopback(config: &vendetta_base::config::Config) -> bool {
    config
        .coordinator
        .as_ref()
        .and_then(|coordinator| parse_url(&coordinator.url))
        .is_some_and(|(_, host, _, _)| is_loopback_host(host))
}

/// The coordinator's URL as the VM reaches it, and whether that is through
/// this host's loopback: a coordinator listens on loopback, and one on this
/// host is reached from the VM at the address its network takes there.
fn guest_url(url: &str) -> Result<(String, bool)> {
    let Some((scheme, host, port, path)) = parse_url(url) else {
        return Ok((url.to_owned(), false));
    };
    // That address leads to 127.0.0.1, never to ::1.
    if host == "[::1]" {
        bail!(
            "{HOST_NEEDS_COORDINATOR}: the coordinator is at {url}, which a VM cannot reach; give it a 127.0.0.1 address"
        );
    }
    if !is_loopback_host(host) {
        return Ok((url.to_owned(), false));
    }
    let port = port.map(|port| format!(":{port}")).unwrap_or_default();
    Ok((format!("{scheme}://{HOST_LOOPBACK}{port}{path}"), true))
}

/// The steps of a create: image, disks and boot, enrollment, link.
fn make(
    context: &Context,
    parent: &str,
    name: &str,
    made: made::Made,
    step: &dyn Fn(&str),
) -> Result<()> {
    step("image");
    let image = host_image(&context.config, &made.kind)?;
    step("disks");
    let driver = vms::driver(context.vms(), &made.kind)?;
    let (url, host_loopback) = guest_url(&coordinator_url(&context.config)?)?;
    let code = invite(name, parent, None)?;
    create_vm(
        &driver,
        &context.state,
        name,
        &made,
        image,
        Enroll {
            url,
            code,
            worker_name: name.to_owned(),
            tags: made.tags.clone(),
        },
        host_loopback,
    )?;
    step("boot");
    step("enroll");
    let worker = linked(name, &Waiting::of_vm(name), step, &mut || Ok(()))?;
    made::update(&context.state, |records| {
        if let Some(record) = records.get_mut(name) {
            record.worker_id = Some(worker);
        }
        Ok(())
    })?;
    Ok(())
}

/// Records host `name` and has the provisioner make its VM, the enrollment
/// in the create call alone; a record of one never made is removed.
fn create_vm(
    driver: &vendetta_provision::Driver,
    state: &std::path::Path,
    name: &str,
    made: &made::Made,
    image: String,
    enroll: Enroll,
    host_loopback: bool,
) -> Result<()> {
    made::update(state, |records| {
        records.insert(name.to_owned(), made.clone());
        Ok(())
    })?;
    let spec = HostSpec {
        name: name.to_owned(),
        image,
        cpus: made.cpus,
        memory: made.memory.clone(),
        disk: made.disk.clone(),
        repository: None,
        version: None,
        config: guest_config(&made.kind, &made.tags),
        enroll,
        host_loopback,
    };
    let created = driver.host::<Value>(HostRequest::Create { spec }, CREATE_DEADLINE);
    if let Err(error) = created {
        // Nothing of it stays when it was never made.
        let exists = driver
            .host::<vendetta_provision::host::Hosts>(HostRequest::Hosts, vms::QUICK)
            .is_ok_and(|hosts| hosts.contains_key(name));
        if !exists {
            let _ = made::update(state, |records| {
                records.remove(name);
                Ok(())
            });
        }
        return Err(error.context("Making the VM"));
    }
    Ok(())
}

/// `method` on the fleet's worker `at`, through the coordinator: the
/// caller is the owner, which the asking worker checked; `at` is dropped
/// from what that worker is given.
pub fn elsewhere(at: &str, method: &str, mut params: Value) -> Result<Value> {
    if let Some(params) = params.as_object_mut() {
        params.remove("at");
    }
    vendetta_base::link::ask_coordinator(
        "fleet_host",
        json!({"worker": at, "method": method, "params": params}),
        FLEET_TIME,
    )
    .map_err(|error| {
        if vendetta_base::link::linked() {
            error
        } else {
            anyhow::anyhow!(
                "{}: {at} is another worker, and the coordinator cannot be reached",
                vendetta_protocol::rpc::coordinator::COORDINATOR_UNREACHABLE
            )
        }
    })
}

/// How long a host call on another worker may take: each answers at once,
/// its work a job.
const FLEET_TIME: Duration = Duration::from_secs(60);

/// How long a host's worker has to link, and where to look when it does not.
struct Waiting {
    most: Duration,
    hint: String,
}

impl Waiting {
    fn of_vm(name: &str) -> Self {
        Self {
            most: LINK_WAIT,
            hint: format!(": see its console with vendetta host shell {name}"),
        }
    }
}

/// Waits for the host's worker to join and link: its id. `up` fails the wait
/// once there is nothing left to wait for.
fn linked(
    name: &str,
    waiting: &Waiting,
    step: &dyn Fn(&str),
    up: &mut dyn FnMut() -> Result<()>,
) -> Result<String> {
    let wait = test_ms("VENDETTA_TEST_HOST_LINK_MS").unwrap_or(waiting.most);
    let end = Instant::now() + wait;
    let mut joined = false;
    loop {
        if let Some(worker) = provisioned().into_iter().find(|worker| worker.name == name) {
            if !joined {
                joined = true;
                step("linked");
            }
            if worker.linked {
                return Ok(worker.id);
            }
        }
        if Instant::now() >= end {
            bail!(
                "{name} is up, but its worker did not {} in {} s{}",
                if joined {
                    "link"
                } else {
                    "join the coordinator"
                },
                wait.as_secs(),
                waiting.hint
            );
        }
        up()?;
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn record(name: &str) -> Result<(Context, made::Made)> {
    let context = Context::load()?;
    let made = made::read(&context.state)?
        .remove(name)
        .with_context(|| format!("No host {name} was made here"))?;
    Ok((context, made))
}

/// [`record`] of a VM: a run is only made and destroyed.
fn record_vm(name: &str) -> Result<(Context, made::Made)> {
    let (context, made) = record(name)?;
    ensure!(
        !made.is_run(),
        "{}: {name} is a run: it is only destroyed",
        vendetta_provision::host::NOT_SUPPORTED
    );
    Ok((context, made))
}

fn refuse_busy(name: &str) -> Result<()> {
    ensure!(
        !BUSY.lock().unwrap().iter().any(|busy| busy == name),
        "{HOST_BUSY}: {name} is being changed now"
    );
    Ok(())
}

/// `host_start`.
pub fn start(name: &str) -> Result<Job> {
    require_admin("host_start")?;
    refuse_busy(name)?;
    let (context, made) = record_vm(name)?;
    let host_loopback = coordinator_loopback(&context.config);
    let job = jobs::begin(Kind::HostStart, None, name, &START_STEPS)?;
    let host = name.to_owned();
    run_job(&job, host.clone(), move |step| {
        step("start");
        vms::driver(context.vms(), &made.kind)?.host::<Value>(
            HostRequest::Start {
                name: host.clone(),
                host_loopback,
            },
            CREATE_DEADLINE,
        )?;
        if made.worker_id.is_some() && vendetta_base::link::linked() {
            linked(&host, &Waiting::of_vm(&host), step, &mut || Ok(()))?;
        }
        Ok(None)
    })?;
    Ok(job)
}

/// `host_stop`.
pub fn stop(name: &str) -> Result<Job> {
    require_admin("host_stop")?;
    refuse_busy(name)?;
    let (context, made) = record_vm(name)?;
    let job = jobs::begin(Kind::HostStop, None, name, &STOP_STEPS)?;
    let host = name.to_owned();
    run_job(&job, host.clone(), move |step| {
        step("stop");
        vms::driver(context.vms(), &made.kind)?
            .host::<Value>(HostRequest::Stop { name: host }, STOP_DEADLINE)?;
        Ok(None)
    })?;
    Ok(job)
}

/// The agents that run on worker `id` now, by title: none while it is not
/// linked.
fn agents_on(id: &str) -> Result<Vec<String>> {
    if !vendetta_base::link::linked() {
        return Ok(Vec::new());
    }
    let answer = vendetta_base::link::coordinator_call(
        "fleet_list",
        json!({"method": "list_agents", "params": {}}),
    )?;
    Ok(agent_titles(&answer, id))
}

/// Of a `fleet_list` of `list_agents`, the titles of worker `id`'s agents.
fn agent_titles(answer: &Value, id: &str) -> Vec<String> {
    answer["workers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|worker| worker["id"] == id)
        .flat_map(|worker| {
            worker["result"]["agents"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .map(|agent| {
            let title = agent["title"].as_str().unwrap_or_default();
            if title.trim().is_empty() {
                agent["provider"].as_str().unwrap_or("an agent").to_owned()
            } else {
                title.to_owned()
            }
        })
        .collect()
}

/// Refused while agents of the host's worker run, naming them.
fn refuse_running_agents(name: &str, made: &made::Made) -> Result<()> {
    let Some(id) = &made.worker_id else {
        return Ok(());
    };
    refuse_busy_with(name, made.is_run(), &agents_on(id)?)
}

fn refuse_busy_with(name: &str, run: bool, running: &[String]) -> Result<()> {
    let whole = if run {
        "cancel it at its service: it is removed within about two minutes".to_owned()
    } else {
        format!("the whole host: `vendetta host stop {name}`")
    };
    ensure!(
        running.is_empty(),
        "{HOST_BUSY}: agents run on {name}: {}. Stop them first, or {whole}",
        running.join(", ")
    );
    Ok(())
}

/// `host_update`: a new OS disk on this install's host image, its home
/// disk kept.
pub fn update(name: &str) -> Result<Job> {
    require_admin("host_update")?;
    refuse_busy(name)?;
    let (context, made) = record_vm(name)?;
    refuse_running_agents(name, &made)?;
    let host_loopback = coordinator_loopback(&context.config);
    let job = jobs::begin(Kind::HostUpdate, None, name, &UPDATE_STEPS)?;
    let host = name.to_owned();
    run_job(&job, host.clone(), move |step| {
        step("image");
        let image = host_image(&context.config, &made.kind)?;
        let driver = vms::driver(context.vms(), &made.kind)?;
        let running = driver
            .host::<vendetta_provision::host::Hosts>(HostRequest::Hosts, vms::QUICK)?
            .get(&host)
            .is_some_and(|info| info.status != Status::Stopped);
        step("stop");
        if running {
            driver.host::<Value>(HostRequest::Stop { name: host.clone() }, STOP_DEADLINE)?;
        }
        step("update");
        driver.host::<Value>(
            HostRequest::Update {
                name: host.clone(),
                image,
            },
            CREATE_DEADLINE,
        )?;
        step("start");
        if running {
            driver.host::<Value>(
                HostRequest::Start {
                    name: host,
                    host_loopback,
                },
                CREATE_DEADLINE,
            )?;
        }
        Ok(None)
    })?;
    Ok(job)
}

/// `host_destroy`: refused while its worker's agents run; then it leaves
/// the coordinator, its VM and disks go, and its record. A run its service
/// says is over is never refused: its worker may be any machine that kept the
/// token. One whose provisioner is not installed any more is only forgotten.
pub fn destroy(name: &str) -> Result<Job> {
    require_admin("host_destroy")?;
    refuse_busy(name)?;
    let (context, made) = record(name)?;
    if let Err(busy) = refuse_running_agents(name, &made)
        && !(made.is_run() && runs::is_over(name, &made.kind))
    {
        return Err(busy);
    }
    let orphan = made.is_run() && !runs::has(&made.kind);
    let steps = match (made.is_run(), orphan) {
        (false, _) => &DESTROY_STEPS[..],
        (true, false) => &DESTROY_RUN_STEPS[..],
        (true, true) => &DESTROY_RUN_STEPS[1..],
    };
    let mut job = jobs::begin(Kind::HostDestroy, None, name, steps)?;
    if orphan {
        let title = format!(
            "Forgetting {name}: the plugin that made it, {}, is not installed, so it may go on \
             at its service",
            made.kind
        );
        job.title = Some(title.clone());
        jobs::update(&job.id, |job| job.title = Some(title));
    }
    let host = name.to_owned();
    run_job(&job, host.clone(), move |step| {
        if orphan {
            return runs::remove(&context, &host, &made, None, step).map(|()| None);
        }
        if made.is_run() {
            return runs::end(&context, &host, &made, step).map(|()| None);
        }
        step("leave");
        if let Some(id) = &made.worker_id
            && provisioned().iter().any(|worker| &worker.id == id)
        {
            leave(id)?;
        }
        step("destroy");
        vms::driver(context.vms(), &made.kind)?
            .host::<Value>(HostRequest::Destroy { name: host.clone() }, CREATE_DEADLINE)?;
        step("forget");
        made::update(&context.state, |records| {
            records.remove(&host);
            Ok(())
        })?;
        Ok(None)
    })?;
    Ok(job)
}

/// `host shell`'s argv: a root shell inside, or `command`.
pub(crate) fn shell_argv(
    config: Option<PathBuf>,
    name: &str,
    command: Vec<String>,
) -> Result<Vec<String>> {
    let context = Context {
        config: vendetta_base::config::Config::load(config)?,
        state: vendetta_protocol_rt::state_directory(),
    };
    let made = made::read(&context.state)?
        .remove(name)
        .with_context(|| format!("No host {name} was made here"))?;
    let command = if command.is_empty() {
        vec!["/bin/bash".into(), "-l".into()]
    } else {
        command
    };
    let vendetta_provision::Argv { argv } = vms::driver(context.vms(), &made.kind)?.host(
        HostRequest::ExecCommand {
            name: name.to_owned(),
            user: None,
            command,
            terminal: Some(vendetta_provision::Terminal {
                env: vec![
                    ("LANG".into(), "C.UTF-8".into()),
                    (
                        "TERM".into(),
                        vendetta_instance::var("TERM").unwrap_or_else(|_| "xterm-256color".into()),
                    ),
                ],
            }),
        },
        vms::QUICK,
    )?;
    ensure!(!argv.is_empty(), "An empty command");
    Ok(argv)
}

#[cfg(test)]
mod tests;
