//! A worker's link to its coordinator (docs/coordinator.md): with a
//! `[coordinator] url` and the id and token `join` wrote to
//! `coordinator/enrollment.json`, the worker dials the coordinator's
//! `/v1/worker`, says hello, and stays linked, pinging, and relinks with
//! backoff when the link ends. With no `[coordinator]` table it never dials,
//! and `coordinator_status` reads `off`: a worker alone works as it did.

use anyhow::{Context, Result, bail, ensure};
use vendetta_base::enrollment::{Enrollment, MASTER_FILE, directory, enrollment, told_master};
use vendetta_base::link::wire::{Line, Own, passed_on};
use vendetta_base::settings::coordinator::endpoint;
use vendetta_coordinator::coordinator::client::{
    self, answer, config_file, dial, exchange_within, one_exchange, settings, tcp, tick,
};
use vendetta_coordinator::coordinator::{now_ms, serve};

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::{
    Event,
    rpc::coordinator::{
        COORDINATOR_UNREACHABLE, CoordinatorStatusReply, HARNESSES_PROTOCOL, HOLDERS_PROTOCOL,
        HOMES_PROTOCOL, Join, Joined, LINK_PROTOCOL, LINK_PROTOCOL_MIN, LinkHello, LinkState,
        ListWorkersReply, MASTER_START_PROTOCOL, MasterStart, PluginRun, PluginRunsReply,
        WorkerSetIcon, WorkerState, job_plugin,
    },
};
use vendetta_protocol_rt::write_private;

/// Keeps what the coordinator said of the Master's worker; a change is the
/// agents' to reread, their Master marks moving with it.
fn remember_master(
    master: Option<vendetta_coordinator::coordinator::MasterWorker>,
    publish: &dyn Fn(&Event),
) {
    let path = directory().join(MASTER_FILE);
    let known: Option<Option<vendetta_coordinator::coordinator::MasterWorker>> =
        std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    if known.as_ref() == Some(&master) {
        return;
    }
    match serde_json::to_vec(&master)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| write_private(&path, &bytes))
    {
        Ok(()) => {
            publish(&Event::Agents);
            publish(&Event::History);
            publish(&Event::Coordinator);
        }
        Err(error) => eprintln!("Coordinator link: keeping the Master's worker: {error:#}"),
    }
}

const APP_FILE: &str = "app.json";

/// The coordinator's own app and the web app's address, as `coordinator_app` answers.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct ToldApp {
    app_url: Option<String>,
    #[serde(default)]
    web_address: Option<String>,
}

/// What the coordinator last said of its own app, kept in `directory`.
fn told_app(directory: &Path) -> ToldApp {
    let kept = std::fs::read(directory.join(APP_FILE)).ok();
    kept.and_then(|kept| serde_json::from_slice(&kept).ok())
        .unwrap_or_default()
}

/// Whether devices reach an app that shows what waits for the owner: the
/// coordinator's, as it last said, or this worker's own.
pub(crate) fn in_an_app() -> bool {
    let config = vendetta_base::config::running()
        .map(Path::to_owned)
        .unwrap_or_else(vendetta_base::config::default_path);
    told_app(&directory()).app_url.is_some() || app_url(&config).is_some()
}

/// This worker's name, as the coordinator lists it.
pub(crate) fn own_name() -> Option<String> {
    let me = vendetta_base::enrollment::worker_id()?;
    let listed = workers().workers.into_iter();
    listed
        .filter(|worker| worker.id == me)
        .map(|worker| super::cards::plain(&worker.name))
        .next()
}

/// Keeps what the coordinator said of its own app in `directory`: whether it changed.
fn remember_app(directory: &Path, app: &ToldApp) -> Result<bool> {
    if told_app(directory) == *app {
        return Ok(false);
    }
    write_private(&directory.join(APP_FILE), &serde_json::to_vec(app)?)?;
    Ok(true)
}

/// Keeps the coordinator's answer of its own app in `directory`: whether it
/// changed. No answer, as from one that is stopping, changes nothing: its app's
/// page needs this worker then.
fn answered_app(directory: &Path, answer: Result<serde_json::Value>) -> Result<bool> {
    remember_app(directory, &serde_json::from_value(answer?)?)
}

/// Asks the coordinator for its own app's address, on a thread and channel
/// of its own: once per link, and again in a while when that fails.
fn ask_app(link: &Arc<vendetta_base::link::Link>, hooks: &Arc<crate::worker::fleet::Hooks>) {
    let (link, hooks) = (link.clone(), hooks.clone());
    let _ = vendetta_instance::Builder::new()
        .name("coordinator app".into())
        .spawn(move || {
            let told = link.lease().and_then(|mut lease| {
                lease.call(
                    "coordinator_app",
                    serde_json::json!({}),
                    Duration::from_secs(20),
                )
            });
            match answered_app(&directory(), told) {
                Ok(true) => (hooks.deliver)(&Event::Coordinator),
                Ok(false) => {}
                Err(error) => {
                    eprintln!("Coordinator link: its app's address: {error:#}");
                    ask_again(&WANT_APP);
                }
            }
        });
}

const WORKERS_FILE: &str = "workers.json";

vendetta_instance::instance_local! {
    /// When the coordinator's workers are asked again: at once as it says they
    /// changed, or a while after it did not answer.
    static WANT_WORKERS: std::sync::Mutex<Option<Instant>> = const { std::sync::Mutex::new(None) };
}

vendetta_instance::instance_local! {
    /// When the coordinator is asked for its app's address again, after it did not answer.
    static WANT_APP: std::sync::Mutex<Option<Instant>> = const { std::sync::Mutex::new(None) };
}

vendetta_instance::instance_local! {
    /// A `list_workers` call is under way: one at a time.
    static ASKING_WORKERS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
}

/// Holds `flag` while one call runs; none while another already does.
struct OneAtATime(&'static std::sync::atomic::AtomicBool);

impl OneAtATime {
    fn start(flag: &'static std::sync::atomic::AtomicBool) -> Option<Self> {
        (!flag.swap(true, std::sync::atomic::Ordering::AcqRel)).then_some(Self(flag))
    }
}

impl Drop for OneAtATime {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Settles the runs this worker made, each minute, on a thread of its own:
/// one whose worker is gone is removed.
fn tidy_runs() {
    vendetta_instance::instance_local! {
        static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    }
    vendetta_instance::instance_local! {
        static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    }
    let every = vendetta_protocol::timer("RUN_TIDY", Duration::from_secs(60));
    let mut last = LAST.lock().unwrap();
    if last.is_some_and(|at| at.elapsed() < every) {
        return;
    }
    let Some(running) = OneAtATime::start(RUNNING.instance_value()) else {
        return;
    };
    *last = Some(Instant::now());
    let _ = vendetta_instance::Builder::new()
        .name("runs".into())
        .spawn(move || {
            let _running = running;
            if let Err(error) = vendetta_people::hosts::runs::tidy() {
                eprintln!("Hosts: looking after the runs made here: {error:#}");
            }
        });
}

/// The coordinator's `workers` event: its list is asked again.
pub(crate) fn want_workers() {
    *WANT_WORKERS.lock().unwrap() = Some(Instant::now());
}

/// How soon a coordinator that did not answer is asked for its workers, or its
/// app's address, again, while this link is up: a relink asks at once.
const WORKERS_AGAIN: Duration = Duration::from_secs(15);

/// The coordinator did not answer: `want` is asked again in a while, or as
/// soon as something else wants it.
fn ask_again(want: &Mutex<Option<Instant>>) {
    let again = vendetta_protocol::timer("WORKERS_AGAIN", WORKERS_AGAIN);
    want.lock()
        .unwrap()
        .get_or_insert_with(|| Instant::now() + again);
}

/// How soon another worker that did not answer is asked for its notes again.
const NOTES_AGAIN: Duration = Duration::from_secs(15);

vendetta_instance::instance_local! {
    /// When this worker's subscribers are told to read the notes again.
    static WANT_NOTES: std::sync::Mutex<Option<Instant>> = const { std::sync::Mutex::new(None) };
}

/// Another worker's notes could not be read: they are read again soon.
pub(crate) fn want_notes() {
    let again = vendetta_protocol::timer("NOTES_AGAIN", NOTES_AGAIN);
    WANT_NOTES
        .lock()
        .unwrap()
        .get_or_insert_with(|| Instant::now() + again);
}

/// Whether a failed ask of the coordinator's workers waits to go again.
#[cfg(test)]
pub(crate) fn workers_asked_again() -> bool {
    WANT_WORKERS
        .lock()
        .unwrap()
        .is_some_and(|at| at > Instant::now())
}

/// Whether a failed ask for the coordinator's app's address waits to go again.
#[cfg(test)]
pub(crate) fn app_asked_again() -> bool {
    WANT_APP.lock().unwrap().is_some()
}

/// What the coordinator last said of its workers, kept in `directory`.
fn told_workers(directory: &Path) -> Option<ListWorkersReply> {
    std::fs::read(directory.join(WORKERS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

/// Keeps the coordinator's list of its workers in `directory`: whether it changed.
fn remember_workers(directory: &Path, workers: &ListWorkersReply) -> Result<bool> {
    if told_workers(directory).as_ref() == Some(workers) {
        return Ok(false);
    }
    write_private(&directory.join(WORKERS_FILE), &serde_json::to_vec(workers)?)?;
    Ok(true)
}

/// Asks the coordinator for its workers, on a thread and channel of its
/// own; kept for `list_workers`, which apps show while the link is down too.
/// One call at a time: asked while one runs, it asks again once that ends.
fn ask_workers(link: &Arc<vendetta_base::link::Link>, hooks: &Arc<crate::worker::fleet::Hooks>) {
    let Some(asking) = OneAtATime::start(ASKING_WORKERS.instance_value()) else {
        want_workers();
        return;
    };
    let (link, hooks) = (link.clone(), hooks.clone());
    let _ = vendetta_instance::Builder::new()
        .name("coordinator workers".into())
        .spawn(move || {
            let _asking = asking;
            let told = link
                .lease()
                .and_then(|mut lease| {
                    lease.call(
                        "list_workers",
                        serde_json::json!({}),
                        Duration::from_secs(20),
                    )
                })
                .and_then(|answer| Ok(serde_json::from_value::<ListWorkersReply>(answer)?));
            let known = workers().workers;
            match told.and_then(|workers| remember_workers(&directory(), &workers)) {
                Ok(true) => {
                    (hooks.deliver)(&Event::Workers);
                    // Cards name their workers: those of one that joined may have been
                    // read while this list lacked it.
                    let changed = vec![vendetta_protocol::secrets::Changed::Requests];
                    crate::worker::fleet::delivered(&hooks, Event::Secrets { changed });
                    if known.iter().any(|worker| !enrolled_with(&worker.id)) {
                        crate::worker::fleet::left(&hooks);
                    }
                }
                Ok(false) => {}
                Err(error) => {
                    eprintln!("Coordinator link: its workers: {error:#}");
                    ask_again(&WANT_WORKERS);
                }
            }
        });
}

/// `list_workers` on a worker: the coordinator's list as it last said it,
/// every other worker unreachable while this one's link is down; none with no
/// coordinator.
pub fn workers() -> ListWorkersReply {
    let Some(enrolled) = enrollment() else {
        return ListWorkersReply::default();
    };
    let mut told = told_workers(&directory()).unwrap_or_default();
    let linked = status().state == LinkState::Linked;
    for worker in &mut told.workers {
        if worker.id == enrolled.worker_id {
            worker.state = if linked {
                WorkerState::Linked
            } else {
                WorkerState::Unreachable
            };
        } else if !linked {
            worker.state = WorkerState::Unreachable;
        }
    }
    told
}

/// Whether worker `id` is one of the coordinator's, as it last said.
pub(crate) fn enrolled_with(id: &str) -> bool {
    workers().workers.iter().any(|worker| worker.id == id)
}

/// `worker_set_icon` on a worker: passed to the coordinator, which keeps it.
pub fn set_icon(set: &WorkerSetIcon) -> Result<()> {
    if let Some(icon) = &set.icon {
        ensure!(
            vendetta_protocol::rpc::coordinator::worker_icon_valid(icon),
            "invalid icon: {icon:?} is neither one of {} nor one emoji",
            vendetta_protocol::rpc::coordinator::WORKER_ICONS.join(", ")
        );
    }
    ensure!(
        enrollment().is_some(),
        "{COORDINATOR_UNREACHABLE}: this worker has no coordinator"
    );
    vendetta_base::link::coordinator_call("worker_set_icon", serde_json::to_value(set)?)?;
    want_workers();
    Ok(())
}

/// A fleet installs method (`plugin_install*`) on a worker: passed to the
/// coordinator, which answers it.
pub fn installs_call(method: &str, params: serde_json::Value) -> Result<serde_json::Value> {
    ensure!(
        enrollment().is_some(),
        "{COORDINATOR_UNREACHABLE}: this worker has no coordinator"
    );
    vendetta_base::link::coordinator_call(method, params)
}

/// Where each plugin that runs once runs: as the coordinator says, or, while it can't be
/// reached, what this computer holds. Nothing with no coordinator.
pub fn plugin_runs() -> PluginRunsReply {
    if enrollment().is_none() {
        return PluginRunsReply::default();
    }
    let asked =
        vendetta_base::link::ask_coordinator("plugin_runs", serde_json::json!({}), RUNS_ASK);
    if let Some(reply) = asked
        .ok()
        .and_then(|reply| serde_json::from_value(reply).ok())
    {
        return reply;
    }
    let me = vendetta_projects::projects::registry::me();
    let held = super::leases::held().into_iter().filter_map(|lease| {
        Some(PluginRun {
            plugin: job_plugin(&lease.job)?.to_owned(),
            job: lease.job,
            runs_on: Some(me.clone()),
            ..PluginRun::default()
        })
    });
    PluginRunsReply {
        away: true,
        jobs: held.collect(),
    }
}

/// How long `plugin_runs` waits for the coordinator before it says what is known here.
const RUNS_ASK: Duration = Duration::from_secs(5);

struct SuspendedPipeEntry {
    pipe: vendetta_link::pipes::SuspendedPipe,
    expires: Instant,
}

fn suspend_ttl() -> Duration {
    vendetta_protocol::timer("PIPE_TTL", Duration::from_secs(30))
}

vendetta_instance::instance_local! {
    static STATUS: Mutex<Option<CoordinatorStatusReply>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    static HANDOVER_STOP: AtomicBool = AtomicBool::new(false);
}
vendetta_instance::instance_local! {
    static STOP_GATE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
}
vendetta_instance::instance_local! {
    static CURRENT_LINK: Mutex<Option<Arc<vendetta_base::link::Link>>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    static LINK_THREAD: Mutex<Option<thread::JoinHandle<()>>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    static SUSPENDED_OPENED: Mutex<Vec<SuspendedPipeEntry>> = Mutex::new(Vec::new());
}
vendetta_instance::instance_local! {
    static SUSPENDED_ACCEPTED: Mutex<Vec<SuspendedPipeEntry>> = Mutex::new(Vec::new());
}

fn wait_or_stop(duration: Duration) -> bool {
    let (lock, cv) = &*STOP_GATE;
    let mut stopped = lock.lock().unwrap();
    if *stopped || HANDOVER_STOP.load(Ordering::Acquire) {
        return true;
    }
    let (guard, _) = cv.wait_timeout(stopped, duration).unwrap();
    stopped = guard;
    *stopped || HANDOVER_STOP.load(Ordering::Acquire)
}

/// Keeps `pipes` of a link that ended: those this worker opened it resumes,
/// and those the coordinator opened, to a proxy served here, it waits for the
/// coordinator to resume.
fn store_suspended(pipes: Vec<vendetta_link::pipes::SuspendedPipe>) {
    if pipes.is_empty() {
        return;
    }
    let expires = Instant::now() + suspend_ttl();
    for pipe in pipes {
        let kept = if opened_by_coordinator(&pipe.target) {
            &SUSPENDED_ACCEPTED
        } else {
            &SUSPENDED_OPENED
        };
        kept.lock()
            .unwrap()
            .push(SuspendedPipeEntry { pipe, expires });
    }
}

/// The coordinator names a target wrapped as its worker's; this worker its own.
fn opened_by_coordinator(target: &str) -> bool {
    target.starts_with("worker:")
}

fn prune_suspended() -> bool {
    let now = Instant::now();
    [&SUSPENDED_OPENED, &SUSPENDED_ACCEPTED]
        .into_iter()
        .map(|kept| {
            let mut kept = kept.lock().unwrap();
            kept.retain(|entry| entry.expires > now);
            !kept.is_empty()
        })
        .fold(false, std::ops::BitOr::bitor)
}

fn clear_suspended() {
    SUSPENDED_OPENED.lock().unwrap().clear();
    SUSPENDED_ACCEPTED.lock().unwrap().clear();
}

/// The accepted pipe `id` of an ended link, for the coordinator to resume.
fn take_accepted(id: &str) -> Option<vendetta_link::pipes::SuspendedPipe> {
    let mut kept = SUSPENDED_ACCEPTED.lock().unwrap();
    let at = kept.iter().position(|entry| entry.pipe.id == id)?;
    let entry = kept.swap_remove(at);
    (entry.expires > Instant::now()).then_some(entry.pipe)
}

/// Adopts suspended pipes handed over from a previous worker process.
pub fn adopt_pipes(pipes: Vec<vendetta_link::pipes::SuspendedPipe>) {
    store_suspended(pipes);
}

/// Suspends active pipes and stops the coordinator link thread for worker handover.
pub fn suspend_for_handover() -> Vec<vendetta_link::pipes::SuspendedPipe> {
    HANDOVER_STOP.store(true, Ordering::Release);
    {
        let (lock, cv) = &*STOP_GATE;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    if let Some(link) = CURRENT_LINK.lock().unwrap().as_ref().cloned() {
        link.request_suspend();
    }
    if let Some(thread) = LINK_THREAD.lock().unwrap().take() {
        let _ = thread.join();
    }
    let now = Instant::now();
    let mut pipes = Vec::new();
    for kept in [&SUSPENDED_OPENED, &SUSPENDED_ACCEPTED] {
        pipes.extend(
            (kept.lock().unwrap().drain(..))
                .filter(|entry| entry.expires > now)
                .map(|entry| entry.pipe),
        );
    }
    pipes
}

/// One call to the coordinator on a channel of its own.
pub fn call(
    method: &str,
    params: serde_json::Value,
    timeout: Duration,
) -> Result<serde_json::Value> {
    let link = CURRENT_LINK.lock().unwrap().clone();
    let link = link.context("coordinator_unreachable: no link to the coordinator")?;
    link.lease()?.call(method, params, timeout)
}

/// `coordinator_status`.
pub fn status() -> CoordinatorStatusReply {
    let mut status = STATUS.lock().unwrap().clone().unwrap_or_default();
    // As it stands now: the link's loop says it only at its next pass, and
    // whoever reads none takes this worker for alone.
    status.worker_id = vendetta_base::enrollment::worker_id();
    status.leases = super::leases::held();
    status.master = enrollment().and_then(|_| told_master());
    status.proxies = vendetta_base::proxies::told().filter(|proxies| proxies.any());
    let app = enrollment()
        .map(|_| told_app(&directory()))
        .unwrap_or_default();
    (status.app_url, status.web_address) = (app.app_url, app.web_address);
    status.worker_name = enrollment()
        .map(|_| vendetta_projects::projects::registry::me())
        .filter(|name| !name.is_empty());
    status.awaits_homes_ms =
        vendetta_agents::agents::homes::awaits().map(|left| left.as_millis() as u64);
    status
}

type Publish = Box<dyn Fn(&Event) + Send + Sync>;

fn set(publish: &Publish, state: LinkState, url: Option<&str>, worker_id: Option<&str>) {
    let changed = {
        let mut status = STATUS.lock().unwrap();
        let current = status.clone().unwrap_or_default();
        let url = url.map(str::to_owned);
        let worker_id = worker_id.map(str::to_owned);
        if current.state == state && current.url == url && current.worker_id == worker_id {
            false
        } else {
            *status = Some(CoordinatorStatusReply {
                state,
                url,
                worker_id,
                worker_name: None,
                since_ms: (state != LinkState::Off).then(now_ms),
                leases: Vec::new(),
                master: None,
                proxies: None,
                app_url: None,
                web_address: None,
                awaits_homes_ms: None,
            });
            true
        }
    };
    if changed {
        publish(&Event::Coordinator);
        // Other workers read unreachable while this one's link is down.
        publish(&Event::Workers);
    }
}

/// Whether this worker has been linked for `time`, or joined no coordinator.
pub fn linked_for(time: Duration) -> bool {
    let linked = (STATUS.lock().unwrap().as_ref())
        .filter(|status| status.state == LinkState::Linked)
        .and_then(|status| status.since_ms);
    enrollment().is_none()
        || linked.is_some_and(|since| now_ms() - since >= time.as_millis() as i64)
}

/// Starts the link's thread; the worker calls this once.
pub fn start(config: Option<PathBuf>, publish: Publish, hooks: crate::worker::fleet::Hooks) {
    let Ok(path) = config_file(config) else {
        return;
    };
    // Before any plugin starts: a joined worker runs leased plugins only under their lease.
    let id = match wanted(&path, enrollment(), None) {
        Ok(wanted) => wanted.map(|(_, enrolled)| enrolled.worker_id),
        Err(id) => Some(id),
    };
    super::leases::enrolled(id.as_deref());
    let thread = vendetta_instance::Builder::new()
        .name("coordinator".into())
        .spawn(move || supervise(&path, &publish, hooks))
        .expect("coordinator thread");
    *LINK_THREAD.lock().unwrap() = Some(thread);
}

/// The coordinator to link to, `None` when joined to none. While the config does not read,
/// `last` stands; with none yet, an enrolled worker is joined but links nowhere: `Err` of its id.
fn wanted(
    path: &Path,
    enrolled: Option<Enrollment>,
    last: Option<&(String, Enrollment)>,
) -> std::result::Result<Option<(String, Enrollment)>, String> {
    let Some(enrolled) = enrolled else {
        return Ok(None);
    };
    match client::read(path) {
        Ok(settings) => Ok(settings.map(|settings| (settings.url, enrolled))),
        Err(_) => last.cloned().map(Some).ok_or(enrolled.worker_id),
    }
}

fn supervise(path: &Path, publish: &Publish, hooks: crate::worker::fleet::Hooks) {
    let hooks = Arc::new(hooks);
    let heartbeat =
        vendetta_protocol_rt::Heartbeat::new("Coordinator link", Duration::from_secs(120));
    let poll = vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2));
    let reconnect_poll = Duration::from_millis(100);
    let mut backoff = vendetta_link::Backoff::default();
    let mut last: Option<(String, Enrollment)> = None;
    let mut fast_retry = false;
    let mut hello_protocol = LINK_PROTOCOL;
    loop {
        if HANDOVER_STOP.load(Ordering::Acquire) {
            break;
        }
        heartbeat.beat();
        // The coordinator's proxies served while joined, gone once not;
        // and other workers' gateways reached through it.
        super::proxies::sync();
        crate::tools::pipe::sync();
        vendetta_agents::agents::group_keeper::follow_keeper();
        let has_pipes = prune_suspended();
        let wanted_now = wanted(path, enrollment(), last.as_ref());
        let Ok(Some((url, enrolled))) = wanted_now else {
            super::leases::enrolled(wanted_now.err().as_deref());
            set(publish, LinkState::Off, None, None);
            clear_suspended();
            last = None;
            fast_retry = false;
            if wait_or_stop(poll) {
                break;
            }
            continue;
        };
        if last.as_ref() != Some(&(url.clone(), enrolled.clone())) {
            // Joined anew, or another coordinator: dial at once.
            backoff.reset();
            last = Some((url.clone(), enrolled.clone()));
            fast_retry = false;
            hello_protocol = LINK_PROTOCOL;
            super::leases::enrolled(Some(&enrolled.worker_id));
        }
        if !backoff.ready() && !fast_retry {
            if STATUS.lock().unwrap().as_ref().map(|s| s.state) != Some(LinkState::Unreachable) {
                set(
                    publish,
                    LinkState::Unreachable,
                    Some(&url),
                    Some(&enrolled.worker_id),
                );
            }
            let urgent = has_pipes || super::proxies::awaiting() > 0;
            let wait_for = if urgent {
                reconnect_poll
            } else {
                poll.min(backoff.wait())
            };
            if wait_or_stop(wait_for) {
                break;
            }
            if has_pipes || super::proxies::awaiting() > 0 {
                backoff.reset();
            }
            continue;
        }
        if fast_retry {
            fast_retry = false;
            backoff.reset();
        }
        if STATUS.lock().unwrap().as_ref().map(|s| s.state) != Some(LinkState::Unreachable) {
            set(
                publish,
                LinkState::Linking,
                Some(&url),
                Some(&enrolled.worker_id),
            );
        }
        let mut was_linked = false;
        let mut again = None;
        let result = linked(
            LinkContext {
                path,
                url: &url,
                enrolled: &enrolled,
                hello_protocol,
                heartbeat: &heartbeat,
                publish,
                hooks: &hooks,
            },
            &mut again,
            || {
                was_linked = true;
                backoff.reset();
                set(
                    publish,
                    LinkState::Linked,
                    Some(&url),
                    Some(&enrolled.worker_id),
                );
            },
        );
        super::leases::unlinked();
        super::plugin_state::unlinked();
        if let Some(protocol) = again {
            hello_protocol = protocol;
            fast_retry = true;
            continue;
        }
        // The newest again at the next: said older than it is, to a coordinator
        // that was updated meanwhile, this worker would seem to need the update.
        hello_protocol = LINK_PROTOCOL;
        if let Err(error) = &result {
            eprintln!("Coordinator link ({url}): {error:#}");
        }
        if HANDOVER_STOP.load(Ordering::Acquire) {
            break;
        }
        let has_pipes = prune_suspended();
        if was_linked && (has_pipes || super::proxies::awaiting() > 0) {
            fast_retry = true;
            if wait_or_stop(Duration::from_millis(50)) {
                break;
            }
            continue;
        }
        backoff.failed();
        if !matches!(wanted(path, enrollment(), last.as_ref()), Ok(None)) {
            set(
                publish,
                LinkState::Unreachable,
                Some(&url),
                Some(&enrolled.worker_id),
            );
        }
    }
}

/// The link protocol to try after a coordinator refused `spoken` with `error`:
/// one number down, as its newest is the one to speak. Calls between workers
/// need more than its oldest.
fn older_protocol(spoken: u32, error: &str) -> Option<u32> {
    (spoken > LINK_PROTOCOL_MIN && error.contains("speaks link protocol")).then(|| spoken - 1)
}

/// The link protocol to try instead of `spoken`, welcomed by a coordinator whose
/// newest is `newest`: it took over from an older one, which had refused more.
fn newer_protocol(spoken: u32, newest: u32) -> Option<u32> {
    let both = newest.min(LINK_PROTOCOL);
    (both > spoken).then_some(both)
}

/// How often the link's loop runs its pass while nothing comes: lease
/// calls, events, and devices are taken there.
pub(crate) const IDLE: Duration = Duration::from_millis(50);

struct LinkContext<'a> {
    path: &'a Path,
    url: &'a str,
    enrolled: &'a Enrollment,
    hello_protocol: u32,
    heartbeat: &'a vendetta_protocol_rt::Heartbeat,
    publish: &'a Publish,
    hooks: &'a Arc<crate::worker::fleet::Hooks>,
}

/// One link: hello, then the link both ways until it ends, goes silent, or
/// this worker leaves or changes coordinator. `up` runs once it is welcome.
/// While it is up, this worker's listings hold the fleet's (`fleet.rs`).
/// `again` is the link protocol to dial with at once instead.
fn linked(ctx: LinkContext<'_>, again: &mut Option<u32>, up: impl FnOnce()) -> Result<()> {
    let LinkContext {
        path,
        url,
        enrolled,
        hello_protocol,
        heartbeat,
        publish,
        hooks,
    } = ctx;
    let mut socket = dial(url, Duration::from_secs(10))?;
    let build = vendetta_people::people::sharing::build_info();
    let (mut plugins_told, plugins_state) = crate::plugins::install::auto::state();
    let mut master_told = master_start(path).unwrap_or_default();
    serve::send(
        &mut socket,
        &Line::Other(Own::Hello(LinkHello {
            worker_id: enrolled.worker_id.clone(),
            token: enrolled.token.clone(),
            protocol: hello_protocol,
            version: build.version,
            revision: build.revision,
            build: build.build,
            app_url: app_url(path),
            master_harness: master_told.harness.clone(),
            master_logins: master_told.logins.clone(),
            plugins_state: Some(plugins_state),
        })),
    )?;
    tick(&socket, Duration::from_millis(500))?;
    let deliver = |event: &Event| (hooks.deliver)(event);
    let (master, negotiated) = match answer(&mut socket, Duration::from_secs(10))? {
        Own::Welcome {
            worker_id,
            master,
            proxies,
            build: _,
            protocol: welcome_protocol,
        } if worker_id == enrolled.worker_id => {
            let newest = welcome_protocol.unwrap_or(LINK_PROTOCOL_MIN);
            // Before anything goes over this link: nothing is cut off.
            *again = newer_protocol(hello_protocol, newest);
            if again.is_some() {
                let _ = socket.close(None);
                let _ = socket.flush();
                bail!("The coordinator speaks link protocol {newest}, newer than {hello_protocol}");
            }
            // Its proxies serve this worker's agents and sandboxes from now on.
            super::proxies::remember(&proxies);
            (master, newest.min(hello_protocol))
        }
        Own::Refused { error } => {
            super::leases::refused();
            *again = older_protocol(hello_protocol, &error);
            bail!("The coordinator refused this worker: {error}");
        }
        other => bail!("Unexpected answer: {other:?}"),
    };
    serve::prepare(tcp(&socket)?)?;
    let accept = {
        let hooks = hooks.clone();
        Box::new(move || (hooks.connect)())
    };
    let on_event = {
        let hooks = hooks.clone();
        Box::new(move |event| crate::worker::fleet::delivered(&hooks, event))
    };
    let (link, lines) =
        vendetta_base::link::Link::new(vendetta_link::Side::Dialer, accept, on_event);
    link.agreed(negotiated);
    super::leases::linked(negotiated);
    let telling = super::fleet_agents::Telling::start(&link, hooks, negotiated)?;
    *CURRENT_LINK.lock().unwrap() = Some(link.clone());
    // What happened while unlinked is the fleet's to reread, not to pass on.
    while hooks.events.lock().unwrap().try_recv().is_ok() {}
    vendetta_base::link::set_link(Some(link.clone()));
    super::proxies::wake_awaiting();
    // Kept once the link is set: a worker told another runs the Master
    // reaches it at once (`start_master`), never "the coordinator is down".
    remember_master(master, &deliver);
    // What this worker held alone before its first link joins the coordinator's.
    if let Some(upload) = vendetta_agents::agents::shared::first_upload() {
        let _ = vendetta_instance::Builder::new()
            .name("coordinator merge".into())
            .spawn(move || vendetta_agents::agents::shared::merge(upload));
    }
    crate::worker::fleet::changed(hooks);
    // Deletions made while unlinked, or that it did not answer.
    crate::worker::fleet::retell_deleted();
    vendetta_agents::agents::message_log::linked();
    super::plugin_state::linked();
    vendetta_agents::agents::homes::linked(negotiated >= HOMES_PROTOCOL);
    vendetta_projects::projects::registry::want_sync();
    *WANT_APP.lock().unwrap() = None;
    ask_app(&link, hooks);
    *WANT_WORKERS.lock().unwrap() = None;
    ask_workers(&link, hooks);
    up();
    if link.resumable_pipes() {
        let now = Instant::now();
        let to_resume: Vec<_> = SUSPENDED_OPENED
            .lock()
            .unwrap()
            .drain(..)
            .filter(|entry| entry.expires > now)
            .map(|entry| entry.pipe)
            .collect();
        if !to_resume.is_empty() {
            link.resume_pipes(to_resume);
        }
    } else {
        clear_suspended();
    }
    let check = vendetta_protocol::timer("COORDINATOR_POLL", Duration::from_secs(2));
    let mut checked = Instant::now();
    let mut devices_told = None;
    let mut holding = super::proxies::holder::Holding::default();
    let mut harnesses_told = None;
    let mut reads_told = None;
    let fd = std::os::fd::AsRawFd::as_raw_fd(tcp(&socket)?);
    let (result, suspended) = vendetta_base::link::drive_suspending(
        &mut socket,
        fd,
        IDLE,
        &link,
        &lines,
        |own| {
            match own {
                Own::Leases { grants } => super::leases::told(&grants),
                Own::Credentials { versions } => super::credentials::told(versions),
                Own::Update { revision } => detached(
                    path,
                    &["update", "apply", "--revision", &revision, "--report"],
                ),
                Own::Rollback { revision } => {
                    detached(path, &["update", "rollback", "--report", &revision])
                }
                Own::Master(master) => remember_master(master, &deliver),
                Own::Devices {
                    devices,
                    revoked,
                    web_push_key,
                } => {
                    if let Err(error) =
                        vendetta_coordinator::app_devices::take(&devices, &revoked, web_push_key)
                    {
                        eprintln!("Coordinator: the app's devices: {error:#}");
                    }
                }
                Own::Shared {
                    store,
                    version,
                    value,
                } => {
                    vendetta_agents::agents::shared::received(&store, version, &value);
                    if store == vendetta_agents::agents::shared::ORDER {
                        publish(&Event::Order);
                    } else if store == vendetta_agents::agents::shared::PINS {
                        publish(&Event::Pins);
                    } else if store == vendetta_agents::agents::shared::DELETIONS {
                        for event in [Event::Deletions, Event::Agents, Event::History] {
                            publish(&event);
                        }
                    } else if store == vendetta_agents::agents::shared::HOMES {
                        // A list shows a chat that moved once, where it is.
                        for event in [Event::Agents, Event::History] {
                            publish(&event);
                        }
                    } else {
                        // Teams and mutes show in every listing.
                        for event in [Event::Teams, Event::Agents] {
                            publish(&event);
                        }
                    }
                }
                Own::Schedules { version, records } => schedules_told(version, records),
                Own::SharedSettings {
                    name,
                    entries,
                    placement,
                    ..
                } => super::shared_settings::told(&name, &entries, &placement),
                Own::Installs(installs) => crate::plugins::install::auto::told(installs),
                Own::ProxyFolders { folders } => super::proxies::folders(folders),
                Own::AgentsAgain {} => telling.again(),
                Own::ListAgain { list } => telling.list_again(&list),
                // Another worker's connection to a proxy served here.
                Own::Connect {
                    s,
                    target,
                    socket,
                    id,
                } => {
                    let path = super::proxies::holder::socket(&target, &socket);
                    link.join_pipe_resumable(s, id, &target, &socket, path);
                }
                // One the last link carried: the coordinator resumes only
                // those of a proxy this worker still serves.
                Own::ResumePipe {
                    s,
                    id,
                    rx_written,
                    wrote_eof,
                } => match take_accepted(&id) {
                    Some(pipe) => link.resume_accepted(s, pipe, rx_written, wrote_eof),
                    None => link.refuse_pipe(s, "Pipe timed out before relink"),
                },
                Own::Proxies(proxies) => {
                    super::proxies::remember(&proxies);
                    super::proxies::refresh();
                    super::proxies::wake_awaiting();
                    publish(&Event::Coordinator);
                    publish(&Event::ProxyTargets);
                }
                Own::ResumedPipe {
                    s,
                    rx_written,
                    wrote_eof,
                } => link.finish_resume_open(s, rx_written, wrote_eof),
                Own::Refused { error } => {
                    super::leases::refused();
                    bail!("The coordinator ended the link: {error}")
                }
                other => bail!("Unexpected line from the coordinator: {other:?}"),
            }
            Ok(())
        },
        || {
            if HANDOVER_STOP.load(Ordering::Acquire) {
                return Ok(false);
            }
            heartbeat.beat();
            if link.answered() {
                super::proxies::wake_awaiting();
            }
            // The grants' calls, each on a channel of its own; the answer is the
            // leases module's to take.
            let (call, changed) = super::leases::calls();
            if changed {
                publish(&Event::Coordinator);
                // A proxy's grant gained or gone: its plugin asks for the fleet's targets.
                publish(&Event::ProxyTargets);
            }
            if let Some(call) = call {
                lease_call(&link, call);
            }
            projects_sync(&link);
            super::shared_settings::retry();
            let workers_due = WANT_WORKERS
                .lock()
                .unwrap()
                .take_if(|at| *at <= Instant::now())
                .is_some();
            if workers_due {
                ask_workers(&link, hooks);
            }
            let app_due = WANT_APP
                .lock()
                .unwrap()
                .take_if(|at| *at <= Instant::now())
                .is_some();
            if app_due {
                ask_app(&link, hooks);
            }
            let notes_due = WANT_NOTES
                .lock()
                .unwrap()
                .take_if(|at| *at <= Instant::now())
                .is_some();
            if notes_due {
                (hooks.deliver)(&Event::Notes);
            }
            if negotiated >= HOLDERS_PROTOCOL {
                holding.tick(&link)?;
            }
            // This worker's own changes, once each per pass.
            let mut events: Vec<Event> = Vec::new();
            while let Ok(event) = hooks.events.lock().unwrap().try_recv() {
                if !events.contains(&event) {
                    events.push(event);
                }
            }
            for event in &events {
                telling.happened(event);
                match event {
                    Event::Agents if telling.tells() => telling.changed(),
                    Event::Ui { plugin } if crate::control::server::is_local_ui_plugin(plugin) => {}
                    event if passed_on(event) => link.event(event),
                    _ => {}
                }
            }
            // This worker's own devices, whenever they change: the
            // coordinator adopts them.
            let now = vendetta_coordinator::app_devices::stamp(
                &vendetta_protocol_rt::notifications_directory(),
            );
            // Told once a link even with none: the coordinator's app waits for
            // the Master's worker's devices before it starts.
            if devices_told != Some(now) {
                let (devices, web_push) =
                    vendetta_coordinator::app_devices::own().unwrap_or_default();
                link.send(&Line::Other(Own::Paired { devices, web_push }))?;
                devices_told = Some(now);
            }
            // Its app's read markers, whole, whenever they change: the
            // coordinator's app reads its chats up to them. A new link sends them again.
            let own_reads = vendetta_protocol_rt::notifications_directory()
                .join(vendetta_protocol_rt::app_reads::OWN);
            let now = vendetta_protocol_rt::app_reads::stamp(&own_reads);
            if now.is_some() && now != reads_told {
                let reads = vendetta_protocol_rt::app_reads::read(&own_reads);
                link.send(&Line::Other(Own::Reads { reads }))?;
                reads_told = now;
            }
            // Its plugins, whenever they change: the coordinator's installs.
            let (version, plugins) = crate::plugins::install::auto::state();
            if version != plugins_told {
                link.send(&Line::Other(Own::PluginsState(plugins)))?;
                plugins_told = version;
            }
            // Its harnesses, whenever another may start here, and what its
            // Master starts on, once that is other than its hello said.
            if negotiated >= HARNESSES_PROTOCOL
                && let Some(known) = super::harnesses::known(path)
            {
                if harnesses_told.as_ref() != Some(&known.harnesses) {
                    link.send(&Line::Other(Own::Harnesses {
                        harnesses: known.harnesses.clone(),
                    }))?;
                    harnesses_told = Some(known.harnesses);
                }
                if negotiated >= MASTER_START_PROTOCOL
                    && let Some(master) = known.master.filter(|master| *master != master_told)
                {
                    link.send(&Line::Other(Own::MasterStart(master.clone())))?;
                    master_told = master;
                }
            }
            if checked.elapsed() >= check {
                checked = Instant::now();
                // Claims made while the coordinator could not hear them.
                sync_claims();
                super::proxies::sync();
                crate::tools::pipe::sync();
                tidy_runs();
                let current = (url.to_owned(), enrolled.clone());
                if wanted(path, enrollment(), Some(&current)) != Ok(Some(current.clone())) {
                    return Ok(false);
                }
            }
            Ok(true)
        },
    );
    *CURRENT_LINK.lock().unwrap() = None;
    vendetta_base::link::set_link(None);
    vendetta_agents::agents::shared::unlinked();
    crate::worker::fleet::changed(hooks);
    if HANDOVER_STOP.load(Ordering::Acquire)
        || matches!(
            wanted(path, enrollment(), Some(&(url.to_owned(), enrolled.clone()))),
            Ok(Some((now, again))) if now == url && again == *enrolled
        )
    {
        store_suspended(suspended);
    }
    let _ = socket.close(None);
    let _ = socket.flush();
    result
}

/// What this worker's Master starts on: `[master.start] harness`, else the
/// default harness, and its logins; neither when it starts by a command of its
/// own. None while the config does not read.
pub(super) fn master_start(path: &Path) -> Option<MasterStart> {
    let config = vendetta_base::config::Config::load(Some(path.to_owned())).ok()?;
    let harness = config
        .master
        .start
        .filter(|start| start.command.is_empty())
        .and_then(|start| {
            start.harness.or_else(|| {
                vendetta_agents::agents::harnesses::default_provider()
                    .ok()
                    .map(|provider| provider.to_string())
            })
        });
    Some(MasterStart {
        logins: harness.as_deref().map(master_logins),
        harness,
    })
}

/// What the Master's harness starts with here, and may: the coordinator
/// judges its rules naming logins with these.
fn master_logins(harness: &str) -> vendetta_protocol::rpc::coordinator::MasterLogins {
    use vendetta_agents::agents::logins;
    let choices = vendetta_projects::rules::choices(harness);
    vendetta_protocol::rpc::coordinator::MasterLogins {
        defaults: logins::wire(&choices.defaults.logins),
        pick: choices.defaults.pick,
        offered: choices
            .offered
            .into_iter()
            .map(
                |(provider, source)| vendetta_protocol::rpc::ui::AgentLogin {
                    provider,
                    source: source.into(),
                },
            )
            .collect(),
    }
}

/// This worker's app endpoint, where apps reach it while the coordinator
/// does not answer: its app plugin's `public_url` as `ws(s)://…/v1`.
fn app_url(path: &Path) -> Option<String> {
    let table = vendetta_base::settings::shared::Layers::read(path)
        .ok()?
        .effective();
    vendetta_coordinator::coordinator::app_url(table.get("plugins")?.get("app")?.as_table())
}

/// Files this worker's projects with the coordinator's when a sync was
/// asked for, on a thread and channel of its own, one at a time, at most
/// every [`SYNC_EVERY`]; a failed one is asked for again.
fn projects_sync(link: &Arc<vendetta_base::link::Link>) {
    use std::sync::atomic::{AtomicBool, Ordering};
    vendetta_instance::instance_local! {
        static RUNNING: AtomicBool = AtomicBool::new(false);
    }
    vendetta_instance::instance_local! {
        static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    }
    const SYNC_EVERY: Duration = Duration::from_millis(500);
    if RUNNING.load(Ordering::Acquire)
        || LAST
            .lock()
            .unwrap()
            .is_some_and(|at| at.elapsed() < SYNC_EVERY)
        || !vendetta_projects::projects::registry::sync_wanted()
    {
        return;
    }
    RUNNING.store(true, Ordering::Release);
    *LAST.lock().unwrap() = Some(Instant::now());
    let link = link.clone();
    let spawned = vendetta_instance::Builder::new()
        .name("projects sync".into())
        .spawn(move || {
            let synced = vendetta_projects::projects::registry::sync(&|method, params| {
                link.lease()?.call(method, params, Duration::from_secs(20))
            });
            if let Err(error) = synced {
                eprintln!("Coordinator link: projects: {error:#}");
                vendetta_projects::projects::registry::want_sync();
            }
            RUNNING.store(false, Ordering::Release);
        });
    if spawned.is_err() {
        RUNNING.store(false, Ordering::Release);
        vendetta_projects::projects::registry::want_sync();
    }
}

/// The coordinator's schedules, taken into this worker's cache off the
/// link's thread: taking them may wait on a run's lock, and the first time
/// records this worker's own with the coordinator through the link.
fn schedules_told(version: u64, records: Vec<vendetta_scheduler::Record>) {
    vendetta_instance::instance_local! {
        static NEWEST: Mutex<Option<(u64, Vec<vendetta_scheduler::Record>)>> = Mutex::new(None);
    }
    vendetta_instance::instance_local! {
        static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    }
    *NEWEST.lock().unwrap() = Some((version, records));
    if BUSY.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let _ = vendetta_instance::Builder::new()
        .name("schedules cache".into())
        .spawn(|| {
            use std::sync::atomic::Ordering;
            loop {
                let next = NEWEST.lock().unwrap().take();
                if let Some((version, records)) = next {
                    if let Err(error) = vendetta_scheduler::cache(
                        &vendetta_projects::scheduling::Worker,
                        version,
                        records,
                    ) {
                        eprintln!("Coordinator: caching the schedules: {error:#}");
                    }
                    continue;
                }
                BUSY.store(false, Ordering::Release);
                // Told again as it finished: this thread takes that too.
                if NEWEST.lock().unwrap().is_none() || BUSY.swap(true, Ordering::AcqRel) {
                    break;
                }
            }
        });
}

/// Tells the coordinator the claims it missed, off the link's thread.
fn sync_claims() {
    vendetta_instance::instance_local! {
        static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    }
    if BUSY.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let _ = vendetta_instance::Builder::new()
        .name("schedule claims".into())
        .spawn(|| {
            if let Err(error) =
                vendetta_scheduler::sync_claims(&vendetta_projects::scheduling::Worker)
            {
                eprintln!("Coordinator: schedule claims: {error:#}");
            }
            BUSY.store(false, std::sync::atomic::Ordering::Release);
        });
}

/// One lease call on a channel of its own, its answer the leases module's;
/// on a thread, since the answer comes through the pass that asked.
fn lease_call(link: &Arc<vendetta_base::link::Link>, call: vendetta_protocol::Frame) {
    let vendetta_protocol::Frame::Request { id, method, params } = call else {
        return;
    };
    let link = link.clone();
    let _ = vendetta_instance::Builder::new()
        .name("lease call".into())
        .spawn(move || {
            let (result, error) = match link
                .lease()
                .and_then(|mut lease| lease.call(&method, params, super::leases::call_within()))
            {
                Ok(result) => (Some(result), None),
                Err(error) => (None, Some(format!("{error:#}"))),
            };
            super::leases::answered(id, result, error);
        });
}

/// This worker's keys' public halves, base64 (`identity.rs`): its Ed25519
/// identity and its X25519 sealing key, made at its first join and kept.
fn keys() -> Result<(String, String)> {
    Ok((
        vendetta_people::identity::public(&vendetta_people::identity::key()?),
        vendetta_people::identity::seal_public()?,
    ))
}

fn host_name() -> String {
    let mut buffer = [0u8; 256];
    // SAFETY: gethostname writes at most the buffer's length.
    let ok = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } == 0;
    let name = if ok {
        let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
        String::from_utf8_lossy(&buffer[..end]).into_owned()
    } else {
        String::new()
    };
    let name = name.split('.').next().unwrap_or_default().trim().to_owned();
    if name.is_empty() {
        "worker".into()
    } else {
        name
    }
}

/// The config at `path` with `[coordinator] url = URL` added.
fn with_table(raw: &str, url: &str) -> String {
    let mut text = raw.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(&format!(
        "[coordinator]\nurl = {}\n",
        toml::Value::String(url.to_owned())
    ));
    text
}

/// The config `raw` without its `[coordinator]` table, every other line kept.
fn without_table(raw: &str) -> String {
    let mut kept = Vec::new();
    let mut skipping = false;
    for line in raw.lines() {
        let header = line.trim_start();
        if header.starts_with('[') {
            let name = header.trim_start_matches('[').trim_start();
            skipping = name.starts_with("coordinator]")
                || name.starts_with("coordinator.")
                || name.starts_with("coordinator ]");
        }
        if !skipping {
            kept.push(line);
        }
    }
    while kept.last().is_some_and(|line| line.trim().is_empty()) {
        kept.pop();
    }
    let mut text = kept.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

/// The config `install.sh` writes where there is none.
const DEFAULT_CONFIG: &str = include_str!("../../integrations/config.toml");

/// The config at `path`; with none yet, the one install.sh puts there, so joining leaves the
/// defaults (a terminal to start agents in) as installing does.
fn config_or_default(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(raw) => Ok(raw),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(DEFAULT_CONFIG.to_owned()),
        Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
    }
}

/// What this worker says of itself to join.
fn asks(code: String, name: String, tags: Vec<String>) -> Result<Join> {
    let (identity_pub, seal_pub) = keys()?;
    let build = vendetta_people::people::sharing::build_info();
    Ok(Join {
        code,
        name,
        os: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        tags,
        version: build.version,
        revision: build.revision,
        build: build.build,
        identity_pub,
        seal_pub,
    })
}

/// Keeps what the coordinator gave this worker, and `config` as its config at `path`, which
/// names the coordinator: its id.
fn keep_joined(path: &Path, config: &str, joined: Joined) -> Result<String> {
    let Joined { worker_id, token } = joined;
    ensure!(
        vendetta_protocol::rpc::coordinator::valid_worker_id(&worker_id),
        "The coordinator gave no worker id"
    );
    write_private(
        &directory().join("enrollment.json"),
        &serde_json::to_vec_pretty(&Enrollment {
            worker_id: worker_id.clone(),
            token,
        })?,
    )?;
    // Forget any confirmation record left over from a previous coordinator.
    super::shared_confirmed::forget()?;
    vendetta_base::install::config::edit(path, |_| Ok(config.to_owned()))
        .with_context(|| format!("Write {}", path.display()))?;
    Ok(worker_id)
}

/// `vendetta coordinator join URL CODE`.
pub fn join(
    config: Option<PathBuf>,
    url: &str,
    code: &str,
    name: Option<String>,
    tags: Vec<String>,
) -> Result<()> {
    endpoint(url)?;
    let path = config_file(config)?;
    let raw = config_or_default(&path)?;
    let current =
        vendetta_base::config::table(&raw).with_context(|| format!("Parse {}", path.display()))?;
    ensure!(
        !current.contains_key("coordinator") && enrollment().is_none(),
        "This worker has joined a coordinator already: `vendetta coordinator leave` first"
    );
    let updated = with_table(&raw, url);
    vendetta_base::config::Config::parse(&updated, &path)?;
    // Tags given here, else the worker's own `[worker] tags`.
    let tags = if tags.is_empty() {
        vendetta_base::config::Config::parse(&updated, &path)?
            .worker
            .tags
    } else {
        tags
    };
    let join = asks(code.to_owned(), name.unwrap_or_else(host_name), tags)?;
    let joined = match join_answer(url, &join)? {
        Own::Joined(joined) => joined,
        Own::Refused { error } => bail!("The coordinator refused: {error}"),
        other => bail!("Unexpected answer: {other:?}"),
    };
    let worker_id = keep_joined(&path, &updated, joined)?;
    println!("Joined {url} as worker {worker_id}; the worker links within a few seconds.");
    Ok(())
}

/// How long `join` keeps asking a coordinator that does not answer.
const JOIN_BUDGET: Duration = Duration::from_secs(45);

/// The coordinator's answer to `join`, asked again while it does not answer
/// within [`JOIN_BUDGET`]: it takes the same worker's join again with the
/// code it redeemed, so an answer lost on a loaded host costs no new code.
fn join_answer(url: &str, join: &Join) -> Result<Own> {
    let deadline = Instant::now() + JOIN_BUDGET;
    let mut said = String::new();
    loop {
        // Dialing and answering each take at most what is left.
        let left = deadline.saturating_duration_since(Instant::now()) / 2;
        match exchange_within(
            url,
            Own::Join(join.clone()),
            left.min(Duration::from_secs(15)),
        ) {
            Err(error) if Instant::now() + Duration::from_secs(2) < deadline => {
                // Once per reason, not once a second.
                let why = format!("{error:#}");
                if why != said {
                    let left = deadline.saturating_duration_since(Instant::now()).as_secs();
                    eprintln!(
                        "No answer from {url}: {why}\nTrying for {left} s more. Ctrl-C stops; nothing has changed here."
                    );
                    said = why;
                }
                thread::sleep(Duration::from_secs(1));
            }
            answer => {
                return answer.with_context(|| format!("{url} did not answer"));
            }
        }
    }
}

/// Removes what the coordinator told this worker, kept in `directory`: its Master, its app's
/// address, its workers, its proxies, and the logins it lacks.
fn forget_coordinator(directory: &Path) {
    for file in [
        MASTER_FILE,
        APP_FILE,
        WORKERS_FILE,
        vendetta_base::proxies::FILE,
        vendetta_people::claude_proxy::LACKS_FILE,
    ] {
        let _ = std::fs::remove_file(directory.join(file));
    }
    crate::plugins::install::auto::forget();
}

/// `vendetta coordinator leave`.
pub fn leave(config: Option<PathBuf>, keep_settings: bool) -> Result<()> {
    let path = config_file(config)?;
    let raw = std::fs::read_to_string(&path).unwrap_or_default();
    let url = settings(&path).map(|settings| settings.url);
    let enrolled = enrollment();
    ensure!(
        url.is_some() || enrolled.is_some(),
        "This worker has joined no coordinator"
    );
    let had_shared = vendetta_protocol::config::shared_path(&path).exists();
    let had_coordinator = raw
        .lines()
        .any(|line| line.trim_start().starts_with("[coordinator"));
    let without = if had_coordinator {
        without_table(&raw)
    } else {
        raw.clone()
    };
    let after = if keep_settings {
        super::shared_settings::copy_into_config(&without, &path).context(
            "Copy the shared settings in force into config.toml; shared.toml stays in place",
        )?
    } else {
        without
    };
    if after != raw {
        let context = if keep_settings {
            "Write config.toml with the shared settings in force; shared.toml stays in place"
        } else {
            "Write config.toml"
        };
        vendetta_base::install::config::edit(&path, |_| Ok(after.clone())).context(context)?;
    }
    // Those whose files are not handed over are this computer's own again.
    let own = (enrolled.as_ref())
        .and_then(|enrolled| {
            vendetta_agents::agents::group_keeper::not_over(&enrolled.worker_id).ok()
        })
        .unwrap_or_default();
    let is_own = |group: &String| own.get(group) == Some(&false);
    let in_groups = vendetta_agents::agents::group_members::checked().is_ok_and(|groups| {
        let mut members = groups.members.iter();
        members.any(|member| member.keeper.is_some() && !is_own(&member.group))
    });
    let told = match (&url, &enrolled) {
        (Some(url), Some(enrolled)) => one_exchange(
            url,
            Own::Leave {
                worker_id: enrolled.worker_id.clone(),
                token: enrolled.token.clone(),
            },
        )
        .and_then(|own| match own {
            Own::Left => Ok(()),
            Own::Refused { error } => bail!("{error}"),
            other => bail!("Unexpected answer: {other:?}"),
        }),
        _ => Err(anyhow::anyhow!("no enrollment to revoke")),
    };
    forget_coordinator(&directory());
    // The coordinator's shared settings go with it.
    match super::shared_settings::forget(&path) {
        Ok(()) if !keep_settings && had_shared => {
            println!(
                "The coordinator's shared settings went with it; pass --keep-settings to keep them in config.toml."
            );
        }
        Ok(()) => {}
        Err(error) => {
            println!("Its shared settings stay in place ({error:#}): remove that file by hand.");
        }
    }
    // The schedules this worker ran are its own again; the others' go.
    if let Some(enrolled) = &enrolled
        && let Err(error) = vendetta_scheduler::left(&enrolled.worker_id)
    {
        println!("The schedules this worker ran stay as they were cached: {error:#}");
    }
    let file = directory().join("enrollment.json");
    if file.exists() {
        std::fs::remove_file(&file).with_context(|| format!("Remove {}", file.display()))?;
    }
    match told {
        Ok(()) => {
            println!("Left the coordinator; this worker works alone.");
            if in_groups {
                println!(
                    "The group chats stay with the coordinator; this computer's agents have left them."
                );
            }
            if own.values().any(|over| !over) {
                println!("The group chats that had not gone there yet are this computer's again.");
            }
        }
        Err(error) => println!(
            "This worker works alone now, but the coordinator was not told ({error:#}). Unless it joins again, run `vendetta coordinator remove` there: its chats then go from every app."
        ),
    }
    Ok(())
}

/// Runs this install's `vendetta --config PATH ARGUMENTS` apart from the
/// worker, which it restarts: in a transient unit of its own when a user
/// service manager runs, so stopping the worker's unit never stops it.
fn detached(path: &Path, arguments: &[&str]) {
    let spawned = (|| -> Result<()> {
        let vendetta = vendetta_coordinator::update::layout::Layout::new()?
            .bin
            .join("vendetta");
        let log = {
            use std::os::unix::fs::OpenOptionsExt;
            vendetta_protocol_rt::private_state_directory(&directory())?;
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(directory().join("update.log"))?
        };
        let mut command = if systemd_user() {
            let mut command = vendetta_instance::command("systemd-run");
            // The worker it restarts stays when the update ends.
            command.args([
                "--user",
                "--quiet",
                "--collect",
                "--property=KillMode=process",
            ]);
            let path = directory().join("update.log");
            for stream in ["StandardOutput", "StandardError"] {
                command.arg(format!("--property={stream}=append:{}", path.display()));
            }
            for (key, value) in std::env::vars_os() {
                use std::os::unix::ffi::OsStrExt;
                if key != "TMUX" && key != "TMUX_PANE" && !value.as_bytes().contains(&b'\n') {
                    let mut assignment = std::ffi::OsString::from("--setenv=");
                    assignment.push(&key);
                    assignment.push("=");
                    assignment.push(&value);
                    command.arg(assignment);
                }
            }
            command.arg("--").arg(&vendetta);
            command
        } else {
            use std::os::unix::process::CommandExt;
            let mut command = vendetta_instance::command(&vendetta);
            command.process_group(0);
            command
        };
        command
            .arg("--config")
            .arg(path)
            .args(arguments)
            .stdin(std::process::Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()
            .context("Start the update")?;
        Ok(())
    })();
    if let Err(error) = spawned {
        eprintln!("Coordinator link: {error:#}");
    }
}

fn systemd_user() -> bool {
    !cfg!(target_os = "macos")
        && vendetta_instance::command("systemctl")
            .args(["--user", "show-environment"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_base::settings::coordinator::{Settings, validate};

    #[test]
    fn an_older_coordinator_is_spoken_to_by_its_newest_protocol() {
        // As its `Registry::link` refuses, each speaking up to `newest`.
        let agreed = |newest: u32| {
            let mut spoken = LINK_PROTOCOL;
            while spoken > newest {
                let error =
                    format!("This coordinator speaks link protocol 6..={newest}, not {spoken}");
                spoken = older_protocol(spoken, &error).unwrap();
            }
            spoken
        };
        for newest in LINK_PROTOCOL_MIN..=LINK_PROTOCOL {
            assert_eq!(agreed(newest), newest);
        }
        assert_eq!(
            older_protocol(LINK_PROTOCOL_MIN, "speaks link protocol 9..=9"),
            None
        );
        let other = "Unknown worker or revoked token: join again";
        assert_eq!(older_protocol(LINK_PROTOCOL, other), None);
    }

    #[test]
    fn a_link_below_the_newest_both_speak_is_made_again_and_no_other() {
        for spoken in LINK_PROTOCOL_MIN..=LINK_PROTOCOL {
            // Older: its newest is what this worker came down to.
            assert_eq!(newer_protocol(spoken, spoken), None);
            assert_eq!(newer_protocol(spoken, LINK_PROTOCOL_MIN), None);
            // Updated meanwhile, to this worker's version or past it.
            let again = (spoken < LINK_PROTOCOL).then_some(LINK_PROTOCOL);
            assert_eq!(newer_protocol(spoken, LINK_PROTOCOL), again);
            assert_eq!(newer_protocol(spoken, LINK_PROTOCOL + 1), again);
        }
    }

    #[test]
    fn join_adds_the_table_and_leave_takes_only_it() {
        let raw = "# mine\n[master]\nenabled = false\n";
        let joined = with_table(raw, "https://c.example");
        assert_eq!(
            joined,
            "# mine\n[master]\nenabled = false\n\n[coordinator]\nurl = \"https://c.example\"\n"
        );
        let mut later = joined.clone();
        later.push_str("\n[plugins.app]\nenabled = true\n");
        assert_eq!(
            without_table(&later),
            "# mine\n[master]\nenabled = false\n\n[plugins.app]\nenabled = true\n"
        );
        assert_eq!(without_table(&with_table("", "http://x")), "");
        assert_eq!(without_table(raw), raw);
    }

    #[test]
    fn joining_with_no_config_keeps_the_installed_defaults() {
        // As `join` writes it where there is no config: a terminal to start agents in.
        let joined = with_table(DEFAULT_CONFIG, "https://c.example");
        let config =
            vendetta_base::config::Config::parse(&joined, std::path::Path::new("/c/config.toml"))
                .unwrap();
        assert!(config.plugins.contains_key("terminal-tmux"), "{joined}");
        assert!(joined.ends_with("[coordinator]\nurl = \"https://c.example\"\n"));
    }

    #[test]
    fn the_app_endpoint_is_its_public_url_as_a_websocket() {
        use vendetta_coordinator::coordinator::app_endpoint as endpoint_of;
        assert_eq!(
            endpoint_of("https://arch.example.ts.net:8743/").as_deref(),
            Some("wss://arch.example.ts.net:8743/v1")
        );
        assert_eq!(
            endpoint_of("http://127.0.0.1:9/v1").as_deref(),
            Some("ws://127.0.0.1:9/v1")
        );
        assert_eq!(endpoint_of("ftp://x"), None);
    }

    #[test]
    fn the_coordinators_app_is_kept_until_it_changes() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        assert_eq!(told_app(directory), ToldApp::default());
        let answer = |web: Option<&str>| serde_json::json!({"app_url": "wss://fleet-app.example/v1", "web_address": web});
        assert!(answered_app(directory, Ok(answer(None))).unwrap());
        assert!(!answered_app(directory, Ok(answer(None))).unwrap());
        let web = Some("https://web.example");
        assert!(
            answered_app(directory, Ok(answer(web))).unwrap(),
            "its web app moved"
        );
        let told = told_app(directory);
        assert_eq!(told.app_url.as_deref(), Some("wss://fleet-app.example/v1"));
        assert_eq!(told.web_address.as_deref(), web);
        assert!(answered_app(directory, Err(anyhow::anyhow!("the link ended"))).is_err());
        assert_eq!(told_app(directory), told);
        assert!(answered_app(directory, Ok(serde_json::json!({ "app_url": null }))).unwrap());
        assert_eq!(told_app(directory), ToldApp::default());
    }

    #[test]
    fn one_call_at_a_time() {
        static FLAG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let first = OneAtATime::start(&FLAG).expect("none under way");
        assert!(OneAtATime::start(&FLAG).is_none(), "one is under way");
        drop(first);
        assert!(OneAtATime::start(&FLAG).is_some(), "the first ended");
    }

    #[test]
    fn leaving_forgets_what_the_coordinator_told() {
        let directory = tempfile::tempdir().unwrap();
        let directory = directory.path();
        let app = ToldApp {
            app_url: Some("wss://fleet-app.example/v1".into()),
            web_address: None,
        };
        assert!(remember_app(directory, &app).unwrap());
        assert!(remember_workers(directory, &ListWorkersReply::default()).unwrap());
        std::fs::write(directory.join(MASTER_FILE), "{}").unwrap();
        let lacked = directory.join(vendetta_people::claude_proxy::LACKS_FILE);
        std::fs::write(directory.join("proxies.json"), "{}").unwrap();
        std::fs::write(&lacked, "[]").unwrap();
        std::fs::write(directory.join("enrollment.json"), "{}").unwrap();
        forget_coordinator(directory);
        assert_eq!(told_app(directory), ToldApp::default());
        assert_eq!(told_workers(directory), None);
        assert!(!directory.join(MASTER_FILE).exists());
        assert!(!directory.join("proxies.json").exists());
        assert!(!lacked.exists());
        assert!(
            directory.join("enrollment.json").exists(),
            "leave removes it itself, last"
        );
    }

    #[test]
    fn a_config_that_does_not_read_leaves_the_worker_joined() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let enrolled = Enrollment {
            worker_id: "w".into(),
            token: "t".into(),
        };
        let last = ("http://127.0.0.1:1".to_owned(), enrolled.clone());
        for unread in ["", "[coordinator", "[coordinator]\nurl = 1\n"] {
            std::fs::write(&path, unread).unwrap();
            let wanted = |last| wanted(&path, Some(enrolled.clone()), last);
            assert_eq!(wanted(Some(&last)), Ok(Some(last.clone())), "{unread:?}");
            assert_eq!(wanted(None), Err("w".into()), "{unread:?}");
        }
        std::fs::write(&path, "[worker]\n").unwrap();
        assert_eq!(wanted(&path, Some(enrolled), Some(&last)), Ok(None));
        std::fs::write(&path, "[coordinator").unwrap();
        assert_eq!(wanted(&path, None, Some(&last)), Ok(None));
    }

    #[test]
    fn a_missing_config_leaves_an_enrolled_worker_joined() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let enrolled = Enrollment {
            worker_id: "00112233aabbccdd".into(),
            token: "none".into(),
        };
        let last = ("http://127.0.0.1:1".to_owned(), enrolled.clone());
        let missing = |last| wanted(&path, Some(enrolled.clone()), last);
        assert_eq!(missing(None), Err(enrolled.worker_id.clone()));
        assert_eq!(missing(Some(&last)), Ok(Some(last.clone())));
        assert_eq!(wanted(&path, None, None), Ok(None));
    }

    #[test]
    fn settings_read_the_url_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(settings(&path), None);
        std::fs::write(&path, "[coordinator]\nurl = \"http://127.0.0.1:1\"\n").unwrap();
        assert_eq!(settings(&path).unwrap().url, "http://127.0.0.1:1");
        assert!(validate(&Some(Settings { url: "nope".into() })).is_err());
    }
}
