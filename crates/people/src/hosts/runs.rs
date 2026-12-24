//! Runs: hosts of a kind an installed provisioner declares (`describe`'s
//! `run`), a service's machines with no image, disks, or sizes of ours. What
//! a project's places offer of them (`placing.rs`), making one as a job, and
//! removing one whose worker is gone. Nothing here names a kind.

use super::{BUSY, CREATING, Context, made, vms};
use crate::people::admin::jobs::{self, Kind as JobKind, State};
use anyhow::{Context as _, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_protocol::rpc::{
    hosts::{HOST_BUSY, ProvisionedWorker, RunKind, VmKind},
    people::{Job, JobResult, Made as JobMade},
    projects::HOST,
};
use vendetta_provision::{
    Driver, Status, VmSupport,
    host::{Enroll, HostDescription, HostRequest, HostSpec, Hosts, Runnable},
};

pub(crate) const STEPS: [&str; 3] = ["create", "enroll", "linked"];

/// How old what a provisioner said may be in a listing before it is asked
/// again, behind it.
const FRESH: Duration = Duration::from_secs(60);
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

/// A run kind installed here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kind {
    pub shown: RunKind,
    support: VmSupport,
}

impl Kind {
    /// It as `host_options` lists it.
    pub(super) fn option(self) -> VmKind {
        let reason = unable(&self);
        VmKind {
            kind: self.shown.kind.clone(),
            available: reason.is_none(),
            reason,
            defaults: Default::default(),
            run: Some(self.shown),
        }
    }
}

#[derive(Default)]
struct Known {
    kinds: Option<(Instant, Vec<Kind>)>,
    /// By kind and repository: what `check` last said; none, not one of its.
    checked: BTreeMap<(String, String), (Instant, Option<VmSupport>)>,
    /// What a listing asked for and found old or missing.
    wanted: BTreeSet<(String, String)>,
    asking: bool,
}

vendetta_instance::instance_local! {
    static KNOWN: Mutex<Known> = Mutex::new(Known::default());
}

fn driver(kind: &str) -> Result<Driver> {
    Driver::find(kind, vms::beside().as_deref(), None)
}

/// The run kinds installed here; none for a person's Vendetta, which makes
/// no hosts.
pub fn kinds() -> Vec<Kind> {
    if vendetta_base::settings::person::is_person() {
        return Vec::new();
    }
    if let Some((at, kinds)) = &KNOWN.lock().unwrap().kinds
        && at.elapsed() < FRESH
    {
        return kinds.clone();
    }
    let kinds: Vec<Kind> = vendetta_provision::installed(vms::beside().as_deref())
        .into_iter()
        .filter(|name| !vms::KINDS.contains(&name.as_str()))
        .filter_map(|name| describe(&name))
        .collect();
    KNOWN.lock().unwrap().kinds = Some((Instant::now(), kinds.clone()));
    kinds
}

/// Provisioner `name` as a run kind; none when it makes no runs.
fn describe(name: &str) -> Option<Kind> {
    let described: HostDescription = driver(name)
        .ok()?
        .host(HostRequest::Describe, Duration::from_secs(5))
        .ok()?;
    let run = described.run?;
    let png = match vendetta_agents::agents::logos::variant(&run.svg) {
        Ok(drawn) => STANDARD.encode(drawn.png),
        Err(error) => {
            eprintln!("Hosts: {name}'s mark: {error:#}");
            return None;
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
        return None;
    }
    Some(Kind {
        shown,
        support: described.support,
    })
}

/// The kind `place` names, `KIND` or `KIND-NAME`, and with a name, the run's.
pub fn parse(place: &str) -> Option<(Kind, Option<String>)> {
    parse_in(&kinds(), place)
}

/// [`parse`], of `kinds`.
pub fn parse_in(kinds: &[Kind], place: &str) -> Option<(Kind, Option<String>)> {
    kinds.iter().find_map(|kind| {
        let rest = place.strip_prefix(kind.shown.kind.as_str())?;
        let named = rest.starts_with('-') && super::valid_name(place);
        (rest.is_empty() || named).then(|| (kind.clone(), named.then(|| place.to_owned())))
    })
}

/// Why no run can be made here at all, whatever the repository.
fn unable(kind: &Kind) -> Option<String> {
    if let Err(error) = super::coordinator() {
        let error = error.to_string();
        let words = error.split_once(": ").map(|(_, words)| words.to_owned());
        return Some(words.unwrap_or(error));
    }
    (!kind.support.available).then(|| {
        let reason = kind.support.reason.clone();
        reason.unwrap_or_else(|| format!("No {} can start here", kind.shown.name))
    })
}

/// Whether a run of `kind` of `repository` can start, as last asked; none
/// when the kind makes none of it, or was not asked yet ([`refresh`]).
pub fn offer(kind: &Kind, repository: &str) -> Option<VmSupport> {
    let key = (kind.shown.kind.clone(), repository.to_owned());
    let mut known = KNOWN.lock().unwrap();
    let held = known.checked.get(&key).cloned();
    if held.as_ref().is_none_or(|(at, _)| at.elapsed() >= FRESH) {
        known.wanted.insert(key);
    }
    drop(known);
    let mut support = held?.1?;
    if let Some(reason) = unable(kind) {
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
    let spawned = vendetta_instance::Builder::new()
        .name("run-kinds".into())
        .spawn(move || {
            let mut by_kind: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (kind, repository) in wanted {
                by_kind.entry(kind).or_default().push(repository);
            }
            let mut changed = false;
            for (kind, repositories) in by_kind {
                changed |= ask(&kind, repositories);
            }
            KNOWN.lock().unwrap().asking = false;
            if changed {
                crate::people::admin::publish(vendetta_protocol::Event::Projects);
            }
        });
    if spawned.is_err() {
        KNOWN.lock().unwrap().asking = false;
    }
}

/// Asks `kind` about `repositories` and keeps what it says; whether that is
/// other than before. One that fails to answer is the reason of each.
fn ask(kind: &str, repositories: Vec<String>) -> bool {
    let request = HostRequest::Check {
        repositories: repositories.clone(),
    };
    let answer = driver(kind).and_then(|driver| driver.host::<Runnable>(request, CHECK));
    let mut known = KNOWN.lock().unwrap();
    let mut changed = false;
    for repository in repositories {
        let support = match &answer {
            Ok(answer) => answer.get(&repository).cloned(),
            Err(error) => Some(VmSupport {
                available: false,
                reason: Some(format!("{error:#}")),
            }),
        };
        let now = (Instant::now(), support);
        let key = (kind.to_owned(), repository);
        let before = known.checked.insert(key, now.clone());
        changed |= before.and_then(|(_, support)| support) != now.1;
    }
    changed
}

/// Refused with the reason unless a run of `kind` of `repository` can start:
/// asked now.
pub fn check(kind: &Kind, repository: &str) -> Result<()> {
    if let Some(reason) = unable(kind) {
        bail!("{reason}");
    }
    ask(&kind.shown.kind, vec![repository.to_owned()]);
    let support = offer(kind, repository)
        .with_context(|| format!("{} is not of {repository}", kind.shown.name))?;
    ensure!(
        support.available,
        "{}",
        support
            .reason
            .unwrap_or_else(|| format!("No {} can start of it", kind.shown.name))
    );
    Ok(())
}

/// Whether a launch on `place` makes a run here: a kind's, unless a worker is
/// called that. The coordinator is asked, which knows one just made first.
pub fn makes(place: &str) -> Result<bool> {
    Ok(match parse(place) {
        Some((_, None)) => true,
        Some((_, Some(name))) => !worker_names()?.contains(&name),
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
    pub kind: &'a Kind,
    /// Its whole name, `KIND-NAME`; none, one after `words`.
    pub name: Option<String>,
    pub words: &'a str,
    /// Its project's clone URL, no login in it.
    pub repository: String,
    /// Its project, whose checkout its worker has before the run is done.
    pub project: Option<String>,
    pub tags: Vec<String>,
}

/// Makes a run as a job, whose target is its name; the job already making the
/// one named.
pub fn make(new: New) -> Result<Job> {
    super::require_admin("host_create")?;
    let context = Context::load()?;
    let parent = super::coordinator()?;
    // One that left, or died long ago, frees its name first.
    tidy()?;
    let kept = made::read(&context.state)?;
    let workers = worker_names()?;
    let mut creating = CREATING.lock().unwrap();
    if let Some(other) = creating.as_ref() {
        if new.name.as_ref() == Some(other)
            && let Some(job) = jobs::list().into_iter().find(|job| {
                job.kind == JobKind::HostCreate
                    && job.state == State::Running
                    && job.target == *other
            })
        {
            return Ok(job);
        }
        bail!("{HOST_BUSY}: {other} is being made: one host at a time");
    }
    let taken = |name: &str| kept.contains_key(name) || workers.contains(name);
    let kind = &new.kind.shown;
    let name = match new.name {
        Some(name) => {
            ensure!(!workers.contains(&name), "There is a worker {name} already");
            ensure!(
                !kept.contains_key(&name),
                "{HOST_BUSY}: {name} was being made as this worker restarted: \
                 it is up or removed within 10 minutes"
            );
            name
        }
        None => free_name(&kind.kind, new.words, taken),
    };
    let job = jobs::begin(JobKind::HostCreate, None, &name, &STEPS)?;
    *creating = Some(name.clone());
    drop(creating);
    let record = made::Made {
        kind: kind.kind.clone(),
        run: true,
        tags: new.tags,
        created_ms: vendetta_protocol::now_ms_i64(),
        ..made::Made::default()
    };
    let (shown, repository, project) = (kind.clone(), new.repository, new.project);
    super::run_job(&job, name.clone(), move |step| {
        let result = up(
            &context, &parent, &name, shown, record, repository, project, step,
        );
        *CREATING.lock().unwrap() = None;
        result.map(|()| Some(JobResult::Made(JobMade { name })))
    })?;
    Ok(job)
}

/// The steps of making a run; nothing of one that failed stays.
#[allow(clippy::too_many_arguments)]
fn up(
    context: &Context,
    parent: &str,
    name: &str,
    shown: RunKind,
    record: made::Made,
    repository: String,
    project: Option<String>,
    step: &dyn Fn(&str),
) -> Result<()> {
    step("create");
    let driver = driver(&record.kind)?;
    let url = super::coordinator_url(&context.config)?;
    let code = super::invite(name, parent, Some(shown))?;
    made::update(&context.state, |records| {
        records.insert(name.to_owned(), record.clone());
        Ok(())
    })?;
    let spec = HostSpec {
        name: name.to_owned(),
        repository: Some(repository),
        config: super::guest_config(&record.kind, &record.tags),
        enroll: Enroll {
            url,
            code: code.clone(),
            worker_name: name.to_owned(),
            tags: record.tags.clone(),
        },
        ..HostSpec::default()
    };
    let linked = driver
        .host::<Value>(HostRequest::Create { spec }, CHANGE)
        // What it ran may repeat what it was given.
        .map_err(|error| anyhow::anyhow!("{}", format!("{error:#}").replace(&code, "CODE")))
        .and_then(|_| {
            step("enroll");
            wait(&driver, name, step)
        });
    match linked {
        Ok(worker) => {
            made::update(&context.state, |records| {
                if let Some(record) = records.get_mut(name) {
                    record.worker_id = Some(worker.clone());
                }
                Ok(())
            })?;
            if let Some(project) = project {
                wait_checkout(&worker, &project);
            }
            Ok(())
        }
        Err(error) => {
            let worker = super::provisioned().into_iter().find(|w| w.name == name);
            if let Err(kept) = remove(context, name, &record, worker.as_ref().map(|w| &*w.id)) {
                eprintln!("Hosts: removing {name}, which failed to start: {kept:#}");
            }
            Err(error)
        }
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
        let Ok(hosts) = driver.host::<Hosts>(HostRequest::Hosts, vms::QUICK) else {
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

/// Waits until worker `id` lists its checkout of `project`; a launch on one
/// that never does clones it there.
fn wait_checkout(id: &str, project: &str) {
    let end = Instant::now() + vendetta_protocol::timer("RUN_CHECKOUT", CHECKOUT_WAIT);
    while Instant::now() < end {
        let answer = vendetta_base::link::coordinator_call(
            "fleet_list",
            json!({"method": "list_projects", "params": {}}),
        )
        .unwrap_or_default();
        let known = answer["workers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|worker| worker["id"] == id)
            .flat_map(|worker| {
                worker["result"]["projects"]
                    .as_array()
                    .into_iter()
                    .flatten()
            })
            .filter(|listed| listed["id"] == project)
            .flat_map(|listed| listed["places"].as_array().into_iter().flatten())
            .any(|place| place["place"] == HOST && place["checkout"].is_string());
        if known {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Removes run `name`: its worker `worker` from the coordinator, the run
/// itself, and its record, which stays when the run could not be ended.
fn remove(context: &Context, name: &str, record: &made::Made, worker: Option<&str>) -> Result<()> {
    if let Some(id) = worker {
        super::leave(id)?;
    }
    driver(&record.kind)?.host::<Value>(HostRequest::Destroy { name: name.into() }, CHANGE)?;
    forget(context, name)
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
    /// Its worker, by id, is gone without leaving, or none ever joined.
    Remove(Option<String>),
}

fn act(
    name: &str,
    made: &made::Made,
    workers: &[ProvisionedWorker],
    gone: Duration,
    now_ms: i64,
) -> Act {
    let gone_ms = gone.as_millis() as u64;
    let worker = workers.iter().find(|worker| match &made.worker_id {
        Some(id) => worker.id == *id,
        None => worker.name == name,
    });
    match worker {
        Some(worker) if !worker.linked && worker.unlinked_ms >= gone_ms => {
            Act::Remove(Some(worker.id.clone()))
        }
        Some(worker) if made.worker_id.is_none() => Act::Adopt(worker.id.clone()),
        Some(_) => Act::Keep,
        None if made.worker_id.is_some() => Act::Forget,
        None if now_ms - made.created_ms >= gone_ms as i64 => Act::Remove(None),
        None => Act::Keep,
    }
}

/// Settles the runs made here that no job works on: one whose worker left is
/// forgotten, one whose worker is unlinked too long is removed as `host
/// destroy` does. The coordinator's answer decides, so none while it is away.
pub fn tidy() -> Result<()> {
    let context = Context::load()?;
    let busy = BUSY.lock().unwrap().clone();
    // Read before the coordinator is asked: a worker recorded here is one it knows.
    let runs: Vec<(String, made::Made)> = made::read(&context.state)?
        .into_iter()
        .filter(|(name, made)| made.run && !busy.contains(name))
        .collect();
    if runs.is_empty() {
        return Ok(());
    }
    let workers = super::ask_provisioned()?;
    let gone = vendetta_protocol::timer("RUN_GONE", GONE);
    for (name, made) in runs {
        let done = match act(
            &name,
            &made,
            &workers,
            gone,
            vendetta_protocol::now_ms_i64(),
        ) {
            Act::Keep => Ok(()),
            Act::Forget => forget(&context, &name),
            Act::Adopt(id) => made::update(&context.state, |records| {
                if let Some(record) = records.get_mut(&name) {
                    record.worker_id = Some(id);
                }
                Ok(())
            }),
            Act::Remove(worker) => {
                eprintln!("Hosts: {name}'s worker is gone: removing it");
                remove(&context, &name, &made, worker.as_deref())
            }
        };
        if let Err(error) = done {
            eprintln!("Hosts: {name}: {error:#}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_is_named_after_its_agent_and_apart_from_the_others() {
        let name = |words: &str, taken: &[&str]| free_name("svc", words, |n| taken.contains(&n));
        assert_eq!(name("Fix the Login!", &[]), "svc-fix-the-login");
        assert_eq!(name("shop", &["svc-shop", "svc-shop-2"]), "svc-shop-3");
        assert_eq!(name("Поправи", &[]), "svc-agent");
        let long = name(&"word ".repeat(40), &[]);
        assert!(super::super::valid_name(&long), "{long}");
    }

    #[test]
    fn only_a_run_whose_worker_is_gone_is_removed() {
        let gone = Duration::from_secs(600);
        let worker = |linked, unlinked_ms| ProvisionedWorker {
            id: "w1".into(),
            name: "svc-a".into(),
            linked,
            unlinked_ms,
        };
        let joined = made::Made {
            worker_id: Some("w1".into()),
            run: true,
            ..Default::default()
        };
        let unjoined = made::Made {
            worker_id: None,
            ..joined.clone()
        };
        let act =
            |made: &made::Made, workers: &[_], now| super::act("svc-a", made, workers, gone, now);
        assert_eq!(act(&joined, &[worker(true, 0)], 0), Act::Keep);
        assert_eq!(act(&joined, &[worker(false, 599_999)], 0), Act::Keep);
        let removed = Act::Remove(Some("w1".into()));
        assert_eq!(act(&joined, &[worker(false, 600_000)], 0), removed);
        assert_eq!(act(&joined, &[], 0), Act::Forget);
        // Cut off as it was made: its worker may still join, for as long as its code lives.
        assert_eq!(act(&unjoined, &[], 599_999), Act::Keep);
        assert_eq!(act(&unjoined, &[], 600_000), Act::Remove(None));
        assert_eq!(
            act(&unjoined, &[worker(true, 0)], 0),
            Act::Adopt("w1".into())
        );
    }
}
