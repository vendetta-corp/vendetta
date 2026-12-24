//! Runs: hosts of a kind an installed provisioner declares (`describe`'s
//! `run`), a service's machines with no image, disks, or sizes of ours. What
//! a project's places offer of them (`placing.rs`), making one as a job, and
//! removing one whose worker is gone. Nothing here names a kind.

use super::{BUSY, Context, made, vms};
use crate::people::admin::jobs::{self, Kind as JobKind, State};
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_protocol::rpc::{
    hosts::{HOST_BUSY, ProvisionedWorker, RunKind},
    people::{Job, JobResult, Made as JobMade},
    projects::{HOST, refusals::PLACE_UNKNOWN},
};
use vendetta_provision::{
    Driver, Status, VmSupport,
    host::{Enroll, HostDescription, HostRequest, HostSpec, Hosts, Runnable},
};

pub(crate) const STEPS: [&str; 3] = ["create", "enroll", "linked"];

/// How old a provisioner's `describe` may be before it is asked again, and
/// its `check` of a repository when it gave no answer.
const FRESH: Duration = Duration::from_secs(60);
/// How old its answer about a repository may be: a launch asks anyway.
const CHECKED: Duration = Duration::from_secs(10 * 60);
/// How long one has to say which repositories it can run.
const CHECK: Duration = Duration::from_secs(15);
/// How long starting or ending one may take.
const CHANGE: Duration = Duration::from_secs(2 * 60);
/// How long its worker has to join and link: as long as its code lives.
const LINK_WAIT: Duration = Duration::from_secs(10 * 60);
/// How long its worker has to say it has the project's checkout.
const CHECKOUT_WAIT: Duration = Duration::from_secs(30);
/// How long its worker may be unlinked before it is taken for gone.
const GONE: Duration = Duration::from_secs(10 * 60);

/// The most of a provisioner's words shown.
const WORDS: usize = 300;

#[derive(Default)]
struct Known {
    kinds: Option<(Instant, Vec<RunKind>)>,
    describing: bool,
    /// By kind and repository: when to ask again, and what `check` last
    /// said; none, not one of its.
    checked: BTreeMap<(String, String), (Instant, Option<VmSupport>)>,
    /// What a listing asked for and found old or missing.
    wanted: BTreeSet<(String, String)>,
    asking: bool,
}

vendetta_instance::instance_local! {
    static KNOWN: Mutex<Known> = Mutex::new(Known::default());
}

vendetta_instance::instance_local! {
    /// Held while a run is named and recorded: no two take one name.
    static NAMING: Mutex<()> = Mutex::new(());
}

fn driver(kind: &str) -> Result<Driver> {
    Driver::find(kind, vms::beside().as_deref(), None).map_err(|error| anyhow!(said(&error)))
}

/// A provisioner's `error` as people are shown it, whatever it printed.
fn said(error: &anyhow::Error) -> String {
    words(&format!("{error:#}"))
}

/// `text` of a provisioner's on one line: no control character, no login,
/// and cut.
fn words(text: &str) -> String {
    let text = vendetta_base::project_identity::without_login(text);
    let plain = text.replace(char::is_control, " ");
    let mut words = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((end, _)) = words.char_indices().nth(WORDS) {
        words.truncate(end);
        words.push('…');
    }
    words
}

/// Asks `driver`, its error as [`said`].
fn call<T: DeserializeOwned>(driver: &Driver, request: HostRequest, within: Duration) -> Result<T> {
    driver
        .host(request, within)
        .map_err(|error| anyhow!(said(&error)))
}

/// The run kinds installed here, as last described; none for a person's
/// Vendetta, which makes no hosts. Described again behind the caller.
pub fn kinds() -> Vec<RunKind> {
    if vendetta_base::settings::person::is_person() {
        return Vec::new();
    }
    let mut known = KNOWN.lock().unwrap();
    let kinds = known.kinds.clone();
    if kinds.as_ref().is_none_or(|(at, _)| at.elapsed() >= FRESH) && !known.describing {
        known.describing = true;
        drop(known);
        behind(describe_all, |known| known.describing = false);
    }
    kinds.map(|(_, kinds)| kinds).unwrap_or_default()
}

/// Runs `work` on a thread of its own, then `done`; when it says something
/// changed, that is told as the projects changing.
fn behind(work: impl FnOnce() -> bool + Send + 'static, done: fn(&mut Known)) {
    let spawned = vendetta_instance::Builder::new()
        .name("run-kinds".into())
        .spawn(move || {
            let changed = work();
            done(&mut KNOWN.lock().unwrap());
            if changed {
                crate::people::admin::publish(vendetta_protocol::Event::Projects);
            }
        });
    if spawned.is_err() {
        done(&mut KNOWN.lock().unwrap());
    }
}

/// Asks each provisioner what it makes; whether that is other than before.
/// One that does not answer now is as it last said.
fn describe_all() -> bool {
    let before = KNOWN.lock().unwrap().kinds.clone();
    let before = before.map(|(_, kinds)| kinds).unwrap_or_default();
    let kinds: Vec<RunKind> = vendetta_provision::installed(vms::beside().as_deref())
        .into_iter()
        .filter(|name| !vms::KINDS.contains(&name.as_str()))
        .filter_map(|name| {
            describe(&name)
                .unwrap_or_else(|_| before.iter().find(|kind| kind.kind == name).cloned())
        })
        .collect();
    let changed = kinds != before;
    KNOWN.lock().unwrap().kinds = Some((Instant::now(), kinds));
    changed
}

/// Provisioner `name` as a run kind; none when it makes no runs.
fn describe(name: &str) -> Result<Option<RunKind>> {
    let described: HostDescription = call(
        &driver(name)?,
        HostRequest::Describe,
        Duration::from_secs(5),
    )?;
    let Some(run) = described.run else {
        return Ok(None);
    };
    let png = match vendetta_agents::agents::logos::variant(&run.svg) {
        Ok(drawn) => STANDARD.encode(drawn.png),
        Err(error) => {
            eprintln!("Hosts: {name}'s mark: {}", said(&error));
            return Ok(None);
        }
    };
    let shown = RunKind {
        kind: name.to_owned(),
        name: run.name,
        glyph: run.glyph,
        svg: run.svg,
        png,
    };
    if !shown.valid() {
        eprintln!("Hosts: {name}'s name or mark is empty or too long");
        return Ok(None);
    }
    Ok(Some(shown))
}

/// The kind `place` names, `KIND` or `KIND-NAME`, and with a name, the run's.
/// Provisioners are asked now when none known has it.
pub fn parse(place: &str) -> Option<(RunKind, Option<String>)> {
    parse_in(&kinds(), place).or_else(|| {
        let old = {
            let known = KNOWN.lock().unwrap();
            let at = known.kinds.as_ref().map(|(at, _)| *at);
            at.is_none_or(|at| at.elapsed() >= FRESH)
        };
        if !old || vendetta_base::settings::person::is_person() {
            return None;
        }
        if describe_all() {
            crate::people::admin::publish(vendetta_protocol::Event::Projects);
        }
        parse_in(&kinds(), place)
    })
}

/// [`parse`], of `kinds`. The name may be none a host can have: [`check_name`].
pub fn parse_in(kinds: &[RunKind], place: &str) -> Option<(RunKind, Option<String>)> {
    kinds.iter().find_map(|kind| {
        let rest = place.strip_prefix(kind.kind.as_str())?;
        let named = rest.starts_with('-') && !rest.contains('/');
        (rest.is_empty() || named).then(|| (kind.clone(), named.then(|| place.to_owned())))
    })
}

/// Refused, saying what a run of `kind` may be named, unless `name` is that.
pub fn check_name(kind: &RunKind, name: &str) -> Result<()> {
    ensure!(
        super::valid_name(name),
        "{PLACE_UNKNOWN}: a new {} is named {}-NAME, NAME of a-z, 0-9 and '-', at most 63 with \
         the kind and not ending in '-'",
        kind.name,
        kind.kind
    );
    Ok(())
}

/// Why no run can be made here at all, whatever the repository.
fn unable() -> Option<String> {
    let error = super::coordinator().err()?.to_string();
    let words = error.split_once(": ").map(|(_, words)| words.to_owned());
    Some(words.unwrap_or(error))
}

/// Whether a run of `kind` of `repository` can start, as last asked; none
/// when the kind makes none of it, or was not asked yet ([`refresh`]).
pub fn offer(kind: &RunKind, repository: &str) -> Option<VmSupport> {
    let key = (kind.kind.clone(), repository.to_owned());
    let mut known = KNOWN.lock().unwrap();
    let held = known.checked.get(&key).cloned();
    if held
        .as_ref()
        .is_none_or(|(until, _)| *until <= Instant::now())
    {
        known.wanted.insert(key);
    }
    drop(known);
    let mut support = held?.1?;
    if let Some(reason) = unable() {
        support = VmSupport {
            available: false,
            reason: Some(reason),
        };
    }
    Some(support)
}

/// Asks, behind the listing that wanted it, what [`offer`] did not know or
/// knew too long; what changed is told as the projects changing.
pub fn refresh() {
    let wanted = {
        let mut known = KNOWN.lock().unwrap();
        if known.asking || known.wanted.is_empty() {
            return;
        }
        known.asking = true;
        std::mem::take(&mut known.wanted)
    };
    behind(
        move || {
            let mut by_kind: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (kind, repository) in wanted {
                by_kind.entry(kind).or_default().push(repository);
            }
            let asked = by_kind
                .into_iter()
                .map(|(kind, repositories)| ask(&kind, repositories));
            asked.fold(false, |changed, now| changed | now)
        },
        |known| known.asking = false,
    );
}

/// Asks `kind` about `repositories` and keeps what it says; whether that is
/// other than before. One that fails to answer is the reason of each.
fn ask(kind: &str, repositories: Vec<String>) -> bool {
    let request = HostRequest::Check {
        repositories: repositories.clone(),
    };
    let answer = driver(kind).and_then(|driver| call::<Runnable>(&driver, request, CHECK));
    let until = Instant::now() + if answer.is_ok() { CHECKED } else { FRESH };
    let mut known = KNOWN.lock().unwrap();
    let mut changed = false;
    for repository in repositories {
        let support = match &answer {
            Ok(answer) => answer.get(&repository).map(|support| VmSupport {
                available: support.available,
                reason: support.reason.as_deref().map(words),
            }),
            Err(error) => Some(VmSupport {
                available: false,
                reason: Some(error.to_string()),
            }),
        };
        let now = (until, support);
        let key = (kind.to_owned(), repository);
        let before = known.checked.insert(key, now.clone());
        changed |= before.and_then(|(_, support)| support) != now.1;
    }
    changed
}

/// Refused with the reason unless a run of `kind` of `repository` can start:
/// asked now.
pub fn check(kind: &RunKind, repository: &str) -> Result<()> {
    if let Some(reason) = unable() {
        bail!("{reason}");
    }
    if ask(&kind.kind, vec![repository.to_owned()]) {
        crate::people::admin::publish(vendetta_protocol::Event::Projects);
    }
    let support =
        offer(kind, repository).with_context(|| format!("{} is not of {repository}", kind.name))?;
    ensure!(
        support.available,
        "{}",
        support
            .reason
            .unwrap_or_else(|| format!("No {} can start of it", kind.name))
    );
    Ok(())
}

/// The job making host `name` here now.
pub fn making(name: &str) -> Option<Job> {
    job_of(name, State::Running)
}

/// The newest job that made or makes host `name`, in `state`.
fn job_of(name: &str, state: State) -> Option<Job> {
    let mut jobs = jobs::list().into_iter();
    jobs.find(|job| job.kind == JobKind::HostCreate && job.target == name && job.state == state)
}

/// Whether a launch on `place` makes a run here, or waits for one being
/// made: a kind's, unless a worker is called that. The coordinator is asked,
/// which knows one just made first.
pub fn makes(place: &str) -> Result<bool> {
    Ok(match parse(place) {
        Some((_, None)) => true,
        Some((_, Some(name))) => making(&name).is_some() || !worker_names()?.contains(&name),
        None => false,
    })
}

/// The fleet's workers by name, asked now.
fn worker_names() -> Result<BTreeSet<String>> {
    let listed: vendetta_protocol::rpc::coordinator::ListWorkersReply = serde_json::from_value(
        vendetta_base::link::coordinator_call("list_workers", json!({}))?,
    )?;
    Ok(listed.workers.into_iter().map(|w| w.name).collect())
}

/// `KIND-WORDS`, with `words` as a host's name spells them, or the first of
/// `KIND-WORDS-2` and on that is not `taken`.
fn free_name(kind: &str, words: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut slug = String::new();
    for c in words.chars().map(|c| c.to_ascii_lowercase()) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(32);
    let slug = match slug.trim_end_matches('-') {
        "" => "agent",
        slug => slug,
    };
    let base = format!("{kind}-{slug}");
    std::iter::once(base.clone())
        .chain((2..).map(|n| format!("{base}-{n}")))
        .find(|name| !taken(name))
        .unwrap_or(base)
}

/// What a new run is of and for.
pub struct New<'a> {
    pub kind: &'a RunKind,
    /// Its whole name, `KIND-NAME`; none, one after `words`.
    pub name: Option<String>,
    pub words: &'a str,
    /// Its project's clone URL, no login in it.
    pub repository: String,
    /// Its project, whose checkout its worker has before the run is done.
    pub project: Option<String>,
}

/// Makes a run as a job, whose target is its name; the job already making the
/// one named.
pub fn make(new: New) -> Result<Job> {
    super::require_admin("host_create")?;
    let context = Context::load()?;
    let parent = super::coordinator()?;
    let named = |records: &made::Records| {
        let name = new.name.as_ref();
        name.is_some_and(|name| records.contains_key(name) && making(name).is_none())
    };
    if named(&made::read(&context.state)?) {
        // One that left, or died long ago, frees its name first.
        tidy()?;
    }
    let naming = NAMING.lock().unwrap();
    if let Some(job) = new.name.as_deref().and_then(making) {
        return Ok(job);
    }
    let kept = made::read(&context.state)?;
    let workers = worker_names()?;
    let kind = new.kind;
    let name = match new.name {
        Some(name) => {
            check_name(kind, &name)?;
            if workers.contains(&name) {
                // Made since the launch was placed: asked again, it goes there.
                return job_of(&name, State::Done)
                    .with_context(|| format!("There is a worker {name} already"));
            }
            if let Some(record) = kept.get(&name) {
                bail!(
                    "{HOST_BUSY}: {name} {}",
                    if record.ending {
                        "could not be ended yet: it is tried again each minute"
                    } else {
                        "was being made as this worker restarted: it is up or removed within \
                         10 minutes"
                    }
                );
            }
            name
        }
        None => free_name(&kind.kind, new.words, |name| {
            kept.contains_key(name) || workers.contains(name) || making(name).is_some()
        }),
    };
    let record = made::Made {
        kind: kind.kind.clone(),
        created_ms: vendetta_protocol::now_ms_i64(),
        ..made::Made::default()
    };
    made::update(&context.state, |records| {
        records.insert(name.clone(), record.clone());
        Ok(())
    })?;
    let job = match jobs::begin(JobKind::HostCreate, None, &name, &STEPS) {
        Ok(job) => job,
        Err(error) => {
            forget(&context, &name)?;
            return Err(error);
        }
    };
    drop(naming);
    let (kind, repository, project) = (kind.clone(), new.repository, new.project);
    super::run_job(&job, name.clone(), move |step| {
        let making = Making {
            context: &context,
            name: &name,
            record: &record,
            step,
        };
        making.up(&parent, kind, repository, project)?;
        Ok(Some(JobResult::Made(JobMade { name })))
    })?;
    Ok(job)
}

/// A run being made by its job.
struct Making<'a> {
    context: &'a Context,
    name: &'a str,
    record: &'a made::Made,
    step: &'a dyn Fn(&str),
}

impl Making<'_> {
    /// The steps of making it. Of one that failed nothing stays, or its
    /// record until the sweep has ended it.
    fn up(
        &self,
        parent: &str,
        kind: RunKind,
        repository: String,
        project: Option<String>,
    ) -> Result<()> {
        let (context, name) = (self.context, self.name);
        (self.step)("create");
        let ready = driver(&self.record.kind).and_then(|driver| {
            let url = super::coordinator_url(&context.config)?;
            Ok((driver, url, super::invite(name, parent, Some(kind))?))
        });
        let (driver, url, code) = match ready {
            Ok(ready) => ready,
            // Nothing was asked for yet.
            Err(error) => {
                forget(context, name)?;
                return Err(error);
            }
        };
        match self.start(&driver, url, &code, repository) {
            Ok(worker) => {
                adopt(context, name, worker)?;
                if let Some(project) = project {
                    wait_checkout(name, &project);
                }
                Ok(())
            }
            Err(error) => {
                if let Err(kept) = remove(context, name, self.record, &|_| {}) {
                    eprintln!("Hosts: {name} failed to start and is ended later: {kept:#}");
                }
                Err(error)
            }
        }
    }

    /// Asks for its machine and waits for its worker: its id.
    fn start(
        &self,
        driver: &Driver,
        url: String,
        code: &str,
        repository: String,
    ) -> Result<String> {
        let spec = HostSpec {
            name: self.name.to_owned(),
            repository: Some(repository),
            config: super::guest_config(&self.record.kind, &[]),
            enroll: Enroll {
                url,
                code: code.to_owned(),
                worker_name: self.name.to_owned(),
                tags: Vec::new(),
            },
            ..HostSpec::default()
        };
        driver
            .host::<Value>(HostRequest::Create { spec }, CHANGE)
            // What it ran may repeat what it was given.
            .map_err(|error| anyhow!(words(&format!("{error:#}").replace(code, "CODE"))))?;
        (self.step)("enroll");
        wait(driver, self.name, self.step)
    }
}

/// Waits for the run's worker to link: its id. A run that ended first says so.
fn wait(driver: &Driver, name: &str, step: &dyn Fn(&str)) -> Result<String> {
    let every = vendetta_protocol::timer("RUN_LOOK", Duration::from_secs(10));
    let mut looked = Instant::now();
    let waiting = super::Waiting {
        most: LINK_WAIT,
        hint: String::new(),
    };
    super::linked(name, &waiting, step, &mut || {
        if looked.elapsed() < every {
            return Ok(());
        }
        looked = Instant::now();
        // One that cannot say now is asked again.
        let Ok(hosts) = call::<Hosts>(driver, HostRequest::Hosts, vms::QUICK) else {
            return Ok(());
        };
        ensure!(
            hosts
                .get(name)
                .is_some_and(|info| info.status != Status::Stopped),
            "{name} ended before its worker linked"
        );
        Ok(())
    })
}

/// Waits until worker `name` has its checkout of `project`; a launch on one
/// that never does clones it there.
fn wait_checkout(name: &str, project: &str) {
    let end = Instant::now() + vendetta_protocol::timer("RUN_CHECKOUT", CHECKOUT_WAIT);
    let launch = json!({"project_id": project, "place": HOST, "check_only": true});
    while Instant::now() < end {
        let checked = vendetta_base::link::coordinator_call(
            "fleet_create",
            json!({"worker": name, "params": launch}),
        );
        if checked.is_ok_and(|checked| checked["checkout"].is_string()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Removes run `name`: the run itself, so that no machine of it can join any
/// more, then its worker from the coordinator, and its record last. What
/// fails leaves the record, by which the sweep starts over.
pub(super) fn remove(
    context: &Context,
    name: &str,
    record: &made::Made,
    step: &dyn Fn(&str),
) -> Result<()> {
    made::update(&context.state, |records| {
        if let Some(record) = records.get_mut(name) {
            record.ending = true;
        }
        Ok(())
    })?;
    step("destroy");
    let destroy = HostRequest::Destroy { name: name.into() };
    call::<Value>(&driver(&record.kind)?, destroy, CHANGE)?;
    step("leave");
    if let Some(worker) = worker_of(name, record, &super::ask_provisioned()?) {
        super::leave(&worker.id)?;
    }
    step("forget");
    forget(context, name)
}

/// The worker of run `name`: its record's, or, joined since, by its name.
fn worker_of<'a>(
    name: &str,
    record: &made::Made,
    workers: &'a [ProvisionedWorker],
) -> Option<&'a ProvisionedWorker> {
    workers.iter().find(|worker| match &record.worker_id {
        Some(id) => worker.id == *id,
        None => worker.name == name,
    })
}

fn adopt(context: &Context, name: &str, worker: String) -> Result<()> {
    made::update(&context.state, |records| {
        if let Some(record) = records.get_mut(name) {
            record.worker_id = Some(worker);
        }
        Ok(())
    })
}

fn forget(context: &Context, name: &str) -> Result<()> {
    made::update(&context.state, |records| {
        records.remove(name);
        Ok(())
    })
}

/// What [`tidy`] does with a run no job works on.
#[derive(Debug, PartialEq, Eq)]
enum Act {
    Keep,
    /// Its worker joined after the worker making it restarted: this is its id.
    Adopt(String),
    /// Its worker left by itself.
    Forget,
    /// Its worker is gone without leaving, none ever joined, or it could not
    /// be ended before.
    Remove,
}

fn act(
    name: &str,
    made: &made::Made,
    workers: &[ProvisionedWorker],
    gone: Duration,
    now_ms: i64,
) -> Act {
    let gone_ms = gone.as_millis() as u64;
    if made.ending {
        return Act::Remove;
    }
    match worker_of(name, made, workers) {
        Some(worker) if !worker.linked && worker.unlinked_ms >= gone_ms => Act::Remove,
        Some(worker) if made.worker_id.is_none() => Act::Adopt(worker.id.clone()),
        Some(_) => Act::Keep,
        None if made.worker_id.is_some() => Act::Forget,
        None if now_ms - made.created_ms >= gone_ms as i64 => Act::Remove,
        None => Act::Keep,
    }
}

/// Settles the runs made here that no job works on: one whose worker left is
/// forgotten, one whose worker is unlinked too long is removed as `host
/// destroy` does. The coordinator's answer decides, so none while it is away.
pub fn tidy() -> Result<()> {
    let context = Context::load()?;
    // Read before the coordinator is asked: a worker recorded here is one it knows.
    let runs: Vec<(String, made::Made)> = made::read(&context.state)?
        .into_iter()
        .filter(|(_, made)| made.is_run())
        .collect();
    if runs.is_empty() {
        return Ok(());
    }
    let workers = super::ask_provisioned()?;
    let gone = vendetta_protocol::timer("RUN_GONE", GONE);
    for (name, made) in runs {
        let now_ms = vendetta_protocol::now_ms_i64();
        let act = act(&name, &made, &workers, gone, now_ms);
        // One a job works on, or changed since, is not the sweep's now.
        let Some(_held) = (act != Act::Keep).then(|| Held::take(&name)).flatten() else {
            continue;
        };
        if made::read(&context.state)?.get(&name) != Some(&made) {
            continue;
        }
        let done = match act {
            Act::Keep => Ok(()),
            Act::Forget => forget(&context, &name),
            Act::Adopt(id) => adopt(&context, &name, id),
            Act::Remove => {
                eprintln!("Hosts: ending {name}, whose worker is gone");
                remove(&context, &name, &made, &|_| {})
            }
        };
        if let Err(error) = done {
            eprintln!("Hosts: {name}: {error:#}");
        }
    }
    Ok(())
}

/// A host held from every job and sweep but this one.
struct Held(String);

impl Held {
    /// None while something else changes it.
    fn take(name: &str) -> Option<Self> {
        let mut busy = BUSY.lock().unwrap();
        if busy.iter().any(|busy| busy == name) {
            return None;
        }
        busy.push(name.to_owned());
        Some(Self(name.to_owned()))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        BUSY.lock().unwrap().retain(|name| *name != self.0);
    }
}

#[cfg(test)]
mod tests;
