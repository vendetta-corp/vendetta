//! The worker's reconciler for project files: it finds `vendetta.toml` at the
//! roots of the projects it knows, keeps a trusted file's schedules in step
//! with it, and keeps its declared agents running: started the first time,
//! resumed whenever they exit, paced, and failed after a crash loop.
use crate::projects::file::{self, Checked, FileStatus, agent_status, schedule_status};
use crate::projects::handle::Handle;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, mpsc::Receiver},
    thread,
    time::{Duration, Instant},
};
use vendetta_agents::agents::bindings::{self, Declared};
use vendetta_agents::agents::handle::Open;
use vendetta_agents::terminals::terminal::Terminal;

/// Tells the owner something: a title and a line.
pub type Alerter = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// Starts watching the worker's agent listings; dropping the receiver ends it.
pub type Watcher =
    Arc<dyn Fn() -> Receiver<vendetta_agents::agents::handle::Listing> + Send + Sync>;

/// How often candidate roots are found again and untrusted files read.
const COLD: Duration = Duration::from_secs(60);
/// Files are read again at least this often; inotify wakes a trusted
/// folder's change at once. `VENDETTA_TEST_PROJECT_READ_MS` in a test.
const WARM: Duration = Duration::from_secs(30);
const PASS: Duration = Duration::from_secs(1);
/// A run shorter than this is a quick exit.
const QUICK: Duration = Duration::from_secs(5 * 60);
/// How long a start has to name a conversation.
const NAMED_WITHIN: Duration = Duration::from_secs(120);
/// The quick exits in a row that mark an agent failed.
const CRASH_LOOP: u32 = 5;
const STARTS_PER_MINUTE: usize = 4;
/// How long a started agent has to appear and take its brief.
/// `VENDETTA_TEST_PROJECT_STARTUP_MS` in a test.
const STARTUP: Duration = Duration::from_secs(30);
const MAX_ROOTS: usize = 512;
/// A sandbox is told its declared agents again at least this often.
const TELL_AGAIN: Duration = Duration::from_secs(30);
/// A sandbox's agent starts in its container and is listed through its link.
const SANDBOX_STARTUP: Duration = Duration::from_secs(60);
/// How long a running sandbox may take to say whether it keeps a conversation.
const SANDBOX_HISTORY_CALL: Duration = Duration::from_secs(10);
/// How often an agent that may stop while idle is checked.
const IDLE_CHECK: Duration = Duration::from_secs(30);
/// How long team updates held for a woken manager wait for it to take input.
const HELD_FOR: Duration = Duration::from_secs(5 * 60);
/// The longest prompt the held updates make together.
const MAX_HELD_TEXT: usize = 60 * 1024;

/// Tests pace restarts a second apart, lift the start limit, check idle stops each second,
/// and look for new project roots each second after the worker starts.
fn fast() -> bool {
    vendetta_instance::var_os("VENDETTA_TEST_FAST_RESTARTS").is_some()
}

fn starts_per_minute() -> usize {
    if fast() { 60 } else { STARTS_PER_MINUTE }
}

fn backoff(quick: u32) -> Duration {
    if fast() {
        return vendetta_protocol::scaled(Duration::from_secs(1));
    }
    match quick {
        0 | 1 => Duration::from_secs(5),
        2 => Duration::from_secs(30),
        3 => Duration::from_secs(120),
        _ => Duration::from_secs(600),
    }
}

vendetta_instance::instance_local! {
    /// The default branches of the projects whose files the reconciler read
    /// last, for the fetch thread.
    static FETCHED: std::sync::Mutex<Vec<crate::projects::branch::DefaultRef>> =
        std::sync::Mutex::new(Vec::new());
}
/// Each project's default branch is fetched this often, so a push from
/// elsewhere is read.
const FETCH_EVERY: Duration = Duration::from_secs(5 * 60);
/// The most projects fetched in one round.
const MAX_FETCHED: usize = 64;

/// Fetches each project's default branch now and then, one at a time, each
/// bounded; its moved ref wakes the reconciler.
fn fetch_loop() {
    let heartbeat = vendetta_protocol::Heartbeat::new("Project fetches", Duration::from_secs(120));
    let mut last: HashMap<PathBuf, Instant> = HashMap::new();
    // Each project's last failure, said once until it changes or clears: a
    // remote that needs a login fails every round.
    let mut failing: HashMap<PathBuf, String> = HashMap::new();
    loop {
        heartbeat.beat();
        let every = vendetta_protocol::timer("PROJECT_FETCH", FETCH_EVERY);
        let due: Vec<_> = FETCHED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter(|at| at.remote.is_some())
            .filter(|at| {
                last.get(&at.common)
                    .is_none_or(|when| when.elapsed() >= every)
            })
            .take(MAX_FETCHED)
            .cloned()
            .collect();
        for at in due {
            heartbeat.beat();
            last.insert(at.common.clone(), Instant::now());
            let failed = crate::projects::branch::fetch(&at)
                .err()
                .map(|error| format!("{error:#}"));
            if let Some(line) = fetch_change(&mut failing, &at.common, failed) {
                eprintln!("{line}");
            }
        }
        last.retain(|_, when| when.elapsed() < every * 4);
        failing.retain(|common, _| last.contains_key(common));
        thread::sleep(every.min(Duration::from_secs(30)));
    }
}

/// What to say of a fetch of `common` that `failed` or not: only a change.
fn fetch_change(
    failing: &mut HashMap<PathBuf, String>,
    common: &Path,
    failed: Option<String>,
) -> Option<String> {
    let folder = common.display();
    match failed {
        Some(error) if failing.get(common) != Some(&error) => {
            failing.insert(common.to_owned(), error.clone());
            Some(format!("Project files: {folder}: {error}"))
        }
        Some(_) => None,
        None => failing
            .remove(common)
            .map(|_| format!("Project files: {folder}: fetched again")),
    }
}

/// Starts the reconciler on its own watched thread.
pub fn start(tmux_socket: PathBuf, watcher: Watcher, alert: Alerter) -> std::io::Result<()> {
    // Inside a sandbox its host runs the project's file: an agent here could
    // act as this worker, and its agents would start twice.
    if vendetta_base::settings::sandboxes::inside() {
        return Ok(());
    }
    vendetta_instance::Builder::new()
        .name("project-fetch".into())
        .spawn(fetch_loop)?;
    vendetta_instance::Builder::new()
        .name("project-files".into())
        .spawn(move || {
            let heartbeat =
                vendetta_protocol::Heartbeat::new("Project files", Duration::from_secs(120));
            let mut reconciler = Reconciler::new(tmux_socket, alert);
            // Agent listings keep the worker scanning: only while a trusted
            // file declares an agent.
            let mut listings: Option<Receiver<vendetta_agents::agents::handle::Listing>> = None;
            loop {
                heartbeat.beat();
                if reconciler.declares() {
                    // A new watcher hears only of changes: registered first, then
                    // a listing, so no change falls between them.
                    if listings.is_none() {
                        listings = Some(watcher());
                        reconciler.live = reconciler
                            .control()
                            .ok()
                            .map(|(control, _)| Arc::new(listed(control)));
                    }
                    let listings = listings.as_mut().expect("just registered");
                    let mut latest = None;
                    while let Ok(listing) = listings.try_recv() {
                        latest = Some(listing);
                    }
                    if let Some(listing) = latest {
                        reconciler.live = Some(listing);
                    }
                } else if listings.take().is_some() {
                    reconciler.live = None;
                }
                if let Err(error) = reconciler.pass(&heartbeat) {
                    eprintln!("Project files: {error:#}");
                }
                if let Some(pass) = next_pass(std::mem::take(&mut reconciler.started)) {
                    let now = Instant::now();
                    reconciler.woken = reconciler
                        .wake
                        .sleep(now + Duration::from_millis(50), now + pass);
                }
            }
        })
        .map(drop)
}

/// How long the reconciler waits before its next pass: none after one that
/// started an agent, so the next due start (still within one in flight and
/// [`STARTS_PER_MINUTE`]) is not a pass late; [`PASS`] otherwise.
fn next_pass(started: bool) -> Option<Duration> {
    (!started).then(|| vendetta_protocol::scaled(PASS))
}

/// What one file was when last read.
#[derive(Default)]
struct Seen {
    text: Option<String>,
    /// The last file that checked, applied while a newer one does not.
    checked: Option<Checked>,
    /// What of it applies: what the owner approved, at the version they
    /// approved in a shared sandbox project.
    applied: Option<Checked>,
    error: Option<String>,
    project: String,
    /// The project the folder was known as when the file was last checked.
    known_as: Option<String>,
    /// The schedules last synced, so an unchanged file syncs nothing.
    synced: Option<Vec<vendetta_scheduler::Schedule>>,
    /// The file is gone or empty, as a branch switch or an editor writing in
    /// place leaves it: no change to what it declared.
    missing: bool,
    /// Why a workflow that applies declares nothing here.
    workflow_note: Option<String>,
}

/// One declared agent's run, in memory.
#[derive(Default)]
struct Run {
    started: Option<Instant>,
    quick: u32,
    next: Option<Instant>,
    /// When it was first seen gone.
    exited: Option<Instant>,
    /// The process counted as its last exit: a listing taken before that
    /// exit still shows it, and must not count it as running again.
    ended: Option<String>,
    /// Why its team placement or brief failed, for its status.
    note: Option<String>,
    team_tried: Option<(String, String)>,
    named: Option<(String, String)>,
    /// When a running sandbox's listing first lacked it: a listing can
    /// trail a start, so only a while gone counts as an exit.
    missing_since: Option<Instant>,
    /// While it may stop idle: its activity key, unchanged since then.
    idle: Option<(String, Instant)>,
    idle_checked: Option<Instant>,
}

/// How long a sandbox agent must be missing from its running sandbox's
/// listing before it counts as exited.
const SANDBOX_GONE: Duration = Duration::from_secs(5);

struct Reconciler {
    socket: PathBuf,
    alert: Alerter,
    control: Option<(
        Box<dyn Handle>,
        Arc<vendetta_agents::terminals::terminal::Terminals>,
    )>,
    /// The worker's own calls that reach sandboxes: their agents are
    /// started, resumed, and placed in teams there.
    routed: Option<Box<dyn Handle>>,
    /// The sandboxes as this pass sees them.
    view: vendetta_people::people::sandboxes::project_file::View,
    /// With a coordinator: the other workers' places, and their agents
    /// this pass, while one of ours is placed there.
    fleet: HashSet<String>,
    fleet_live: Vec<Value>,
    /// What each sandbox was last told its declared agents are, and when.
    told: HashMap<String, (Vec<String>, Instant)>,
    /// Declared agents told to the owner as waiting for a sandbox, until placed.
    waiting: HashSet<(String, String)>,
    live: Option<vendetta_agents::agents::handle::Listing>,
    roots: BTreeSet<String>,
    /// The project each root is known as, for a file that names none.
    known_as: HashMap<String, String>,
    roots_at: Option<Instant>,
    read_at: Option<Instant>,
    last_trust: Option<file::Trust>,
    files: BTreeMap<String, Seen>,
    runs: HashMap<(String, String), Run>,
    starts: VecDeque<Instant>,
    wake: vendetta_base::file_wake::Wake,
    /// Started with the worker: a recorded start whose outcome is unknown.
    first: bool,
    /// A watched folder changed.
    woken: bool,
    /// The last pass started an agent.
    started: bool,
    born: Instant,
    /// Each folder's repository's default branch, as last read with the
    /// files: each pass asks twice for every trusted root.
    refs: std::cell::RefCell<HashMap<String, Option<crate::projects::branch::DefaultRef>>>,
    /// The workflows as last applied: a change applies the files again.
    workflows_at: Vec<(String, String)>,
}

impl Reconciler {
    fn new(socket: PathBuf, alert: Alerter) -> Self {
        Self {
            socket,
            alert,
            control: None,
            routed: None,
            view: Default::default(),
            fleet: HashSet::new(),
            fleet_live: Vec::new(),
            told: HashMap::new(),
            waiting: HashSet::new(),
            live: None,
            roots: BTreeSet::new(),
            known_as: HashMap::new(),
            roots_at: None,
            read_at: None,
            last_trust: None,
            files: BTreeMap::new(),
            runs: HashMap::new(),
            starts: VecDeque::new(),
            wake: vendetta_base::file_wake::Wake::new(),
            first: true,
            woken: false,
            started: false,
            refs: Default::default(),
            born: Instant::now(),
            workflows_at: Vec::new(),
        }
    }

    fn control(
        &mut self,
    ) -> Result<(
        &mut dyn Handle,
        Arc<vendetta_agents::terminals::terminal::Terminals>,
    )> {
        if self.control.is_none() {
            let host = vendetta_agents::terminals::terminal::open(Some(self.socket.clone()))?;
            let control = crate::projects::handle::open(
                host.clone(),
                Open {
                    local_only: true,
                    ..Default::default()
                },
            );
            self.control = Some((control, host));
        }
        let (control, host) = self.control.as_mut().expect("just opened");
        Ok((&mut **control, host.clone()))
    }

    /// A control whose calls about sandbox agents go to their sandbox, as
    /// the worker's own: no owner, no agent.
    fn routed(&mut self) -> Result<&mut dyn Handle> {
        if self.routed.is_none() {
            let host = self.control()?.1;
            self.routed = Some(crate::projects::handle::open(
                host,
                Open {
                    without_peers: true,
                    ..Default::default()
                },
            ));
        }
        Ok(self.routed.as_deref_mut().expect("just made"))
    }

    /// Whether a trusted folder has an agent to keep running.
    fn declares(&self) -> bool {
        let Some(trust) = &self.last_trust else {
            return false;
        };
        bindings::current().is_ok_and(|store| {
            store
                .agents
                .iter()
                .any(|agent| agent.active() && trust.trusts(&agent.folder))
        }) || self.files.iter().any(|(folder, seen)| {
            trust.trusts(folder)
                && seen
                    .checked
                    .as_ref()
                    .is_some_and(|checked| !checked.agents.is_empty())
        })
    }

    fn master(&self) -> Option<String> {
        vendetta_agents::agents::master_start::project(&self.socket)
            .ok()
            .flatten()
            .map(str::to_owned)
    }

    fn pass(&mut self, heartbeat: &vendetta_protocol::Heartbeat) -> Result<()> {
        let now = Instant::now();
        if self.first {
            settle_uncertain_starts()?;
            self.first = false;
        }
        let trust = file::trust()?;
        let bound: HashSet<String> = bindings::current()
            .map(|store| {
                store
                    .agents
                    .iter()
                    .flat_map(|agent| [agent.folder.clone(), agent.root().to_owned()])
                    .collect()
            })
            .unwrap_or_default();
        self.view = vendetta_people::people::sandboxes::project_file::View::now(|clone| {
            trust.trusts(clone) || bound.contains(clone)
        });
        let trust_changed = self.last_trust.as_ref() != Some(&trust);
        self.last_trust = Some(trust.clone());
        // Soon after the worker starts its terminals may still be coming up.
        let every = if now.duration_since(self.born) < COLD {
            vendetta_protocol::scaled(Duration::from_secs(if fast() { 1 } else { 5 }))
        } else {
            COLD
        };
        // A root found since the last pass has its file read at once.
        let mut new_roots = false;
        if trust_changed
            || self
                .roots_at
                .is_none_or(|at| now.duration_since(at) >= every)
        {
            self.roots_at = Some(now);
            let before = self.roots.clone();
            self.find_roots();
            new_roots = !self.roots.is_subset(&before);
        }
        // Before any file applies: bindings this worker now runs, taken up.
        self.hand_over(heartbeat);
        let restarts: Vec<_> = std::mem::take(&mut *bindings::RESTARTS.lock().unwrap());
        for key in restarts {
            self.runs.remove(&key);
        }
        let due = std::mem::take(&mut self.woken)
            || self.read_at.is_none_or(|at| {
                now.duration_since(at) >= vendetta_protocol::timer("PROJECT_READ", WARM)
            });
        let workflows = crate::workflows::resolve::digests();
        let workflows_changed = workflows != self.workflows_at;
        self.workflows_at = workflows;
        let read = due || trust_changed || new_roots || workflows_changed;
        if read {
            self.read_at = Some(now);
            self.refs.get_mut().clear();
            self.read_files();
        }
        // A trusted project's default branch moving, by a fetch or a push.
        let watched: HashSet<PathBuf> = self
            .roots
            .iter()
            .filter(|root| trust.trusts(root))
            .filter_map(|root| {
                let at = self.default_ref(root)?;
                Some(match &at.remote {
                    Some(remote) => at.common.join("refs/remotes").join(remote),
                    None => at.common.join("refs/heads"),
                })
            })
            .collect();
        self.wake.watch(&watched);
        if read {
            self.apply(&trust)?;
        }
        heartbeat.beat();
        self.fleet_pass();
        if self.live.is_some() {
            self.agents(&trust, heartbeat)?;
        }
        self.tell_sandboxes();
        self.publish(&trust);
        self.publish_workflows(&trust, heartbeat);
        Ok(())
    }

    /// The workflows each trusted file applies, by its project, as the
    /// owner approved them: a file that stopped checking keeps its last.
    /// With a coordinator, those of the files this worker runs are sent up,
    /// and those other workers run are taken from it, so a project's agents
    /// read them on every worker.
    fn publish_workflows(&self, trust: &file::Trust, heartbeat: &vendetta_protocol::Heartbeat) {
        let mut projects: HashMap<String, Vec<String>> = HashMap::new();
        let mut add = |project: String, workflows: &[String]| {
            let names = projects.entry(project).or_default();
            for name in workflows {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
        };
        let mut own: HashMap<String, Vec<String>> = HashMap::new();
        for (folder, seen) in &self.files {
            let Some(applied) = seen.applied.as_ref().filter(|_| trust.trusts(folder)) else {
                continue;
            };
            if applied.workflows.is_empty() {
                continue;
            }
            let id = file::project_key(folder);
            let named = id.as_deref().and_then(crate::projects::registry::name_of);
            for project in std::iter::once(applied.project.clone()).chain(named) {
                add(project, &applied.workflows);
            }
            if let Some(id) = id {
                own.insert(id, applied.workflows.clone());
            }
        }
        let shared = crate::projects::registry::shared_workflows();
        for (id, workflows) in &shared {
            if own.contains_key(id) || !trust.projects.contains_key(id) {
                continue;
            }
            if let Some(project) = crate::projects::registry::name_of(id) {
                add(project, workflows);
            }
        }
        crate::workflows::resolve::set_project_files(projects);
        if !crate::projects::registry::coordinated() || !vendetta_base::link::linked() {
            return;
        }
        let store = crate::projects::registry::store();
        let runs: BTreeSet<String> = self
            .roots
            .iter()
            .filter_map(|root| file::project_key(root))
            .filter(|id| store.runs_declared(id))
            .collect();
        for id in runs {
            let want = own.get(&id).cloned().unwrap_or_default();
            if shared.get(&id).cloned().unwrap_or_default() == want {
                continue;
            }
            heartbeat.beat();
            if let Err(error) = crate::projects::registry::share_workflows(&id, want) {
                eprintln!("Project files: workflows of {id} not sent: {error:#}");
            }
        }
    }

    /// The roots of the projects the worker knows: of agents running and
    /// recorded, of tmux sessions, and every trusted folder; and the project
    /// each is known as.
    fn find_roots(&mut self) {
        // Each folder with the project it shows under, best evidence first:
        // a tmux session there, an agent running there, one recorded.
        let mut found: Vec<(String, String, u8)> = Vec::new();
        let text = |value: &Value, key: &str| value[key].as_str().unwrap_or_default().to_owned();
        if let Some(live) = &self.live {
            // Another worker's agent, listed with a coordinator, names a folder
            // there, never one here, whatever this host has at that path.
            found.extend(
                live.iter()
                    .filter(|agent| agent.get("worker").is_none())
                    .map(|agent| (text(agent, "cwd"), text(agent, "project"), 1)),
            );
        }
        if let Ok((control, host)) = self.control() {
            if let Ok(history) = control.call("list_history", json!({"limit": 2000})) {
                found.extend(
                    history["entries"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|entry| (text(entry, "cwd"), text(entry, "project"), 2)),
                );
            }
            if let Ok((_, sessions)) = host.sessions() {
                found.extend(
                    sessions
                        .into_iter()
                        .map(|session| (session.cwd, session.name, 0)),
                );
            }
        }
        // Every project's checkouts on this host, as their repository's root.
        let mut roots: BTreeSet<String> = crate::projects::registry::records()
            .unwrap_or_default()
            .iter()
            .flat_map(|record| record.checkouts.iter())
            .filter(|checkout| {
                checkout.place == vendetta_protocol::rpc::projects::HOST
                    && checkout.state == vendetta_protocol::rpc::projects::CheckoutState::Present
            })
            .filter_map(|checkout| file::root_of(Path::new(&checkout.path)))
            .filter_map(|root| root.to_str().map(str::to_owned))
            .take(MAX_ROOTS)
            .collect();
        let store = bindings::store().unwrap_or_default();
        let mut root_of: HashMap<String, Option<String>> = HashMap::new();
        let mut names: HashMap<String, Vec<(u8, String)>> = HashMap::new();
        for (cwd, project, tier) in found {
            if cwd.is_empty() {
                continue;
            }
            if !root_of.contains_key(&cwd) && roots.len() >= MAX_ROOTS {
                continue;
            }
            let root = root_of
                .entry(cwd.clone())
                .or_insert_with(|| {
                    file::root_of(Path::new(&cwd)).and_then(|root| root.to_str().map(str::to_owned))
                })
                .clone();
            let Some(root) = root else { continue };
            roots.insert(root.clone());
            if !project.is_empty() {
                names.entry(root).or_default().push((tier, project));
            }
        }
        roots.extend(store.agents.iter().map(|agent| agent.folder.clone()));
        // Each sandbox project's clone, read through its sandbox and known
        // as it: its agents run there.
        for (clone, sandbox) in vendetta_people::people::sandboxes::project_file::roots() {
            names.entry(clone.clone()).or_default().push((0, sandbox));
            roots.insert(clone);
        }
        // One root per project: a sandbox project's clone, where its agents
        // run, before a checkout of the same repository on this host.
        let mut by_project: HashMap<String, String> = HashMap::new();
        let clones: HashSet<String> = vendetta_people::people::sandboxes::project_file::roots()
            .into_iter()
            .map(|(clone, _)| clone)
            .collect();
        // Then its main checkout, then any other folder named before.
        let rank = |root: &String| {
            if clones.contains(root) {
                0
            } else if file::root_of(Path::new(root)).is_some_and(|main| main == Path::new(root)) {
                1
            } else {
                2
            }
        };
        for root in &roots {
            let Some(key) = file::project_key(root) else {
                continue;
            };
            if by_project
                .get(&key)
                .is_none_or(|kept| rank(root) < rank(kept))
            {
                by_project.insert(key, root.clone());
            }
        }
        let kept: HashSet<&String> = by_project.values().collect();
        roots.retain(|root| kept.contains(root) || file::project_key(root).is_none());
        // With a coordinator, one worker of those with a checkout runs a
        // project's declared agents: the others leave its file alone.
        let projects = crate::projects::registry::store();
        roots.retain(|root| file::project_key(root).is_none_or(|key| projects.runs_declared(&key)));
        self.known_as = roots
            .iter()
            .filter_map(|root| {
                // Where the folder's declared agents already run, while that is
                // still a name it shows under; else the best evidence.
                let names = names.get(root);
                let declared = store
                    .agents
                    .iter()
                    .filter(|agent| agent.folder == *root && !agent.superseded)
                    .find_map(|agent| agent.spec.project.clone());
                let shown =
                    |name: &String| names.is_some_and(|names| names.iter().any(|(_, n)| n == name));
                declared
                    .filter(|name| names.is_none() || shown(name))
                    .or_else(|| {
                        names?
                            .iter()
                            .min_by_key(|(tier, _)| *tier)
                            .map(|(_, name)| name.clone())
                    })
                    .map(|name| (root.clone(), name))
            })
            .collect();
        self.roots = roots;
    }

    fn read_files(&mut self) {
        let master = self.master();
        let mut fetched = Vec::new();
        for root in self.roots.clone() {
            // From the default branch, as last fetched: a sandbox project's
            // from its repository on this host.
            let read =
                crate::projects::branch::read(&file::repository_of(&root)).map(|(at, read)| {
                    if let Some(at) = at {
                        fetched.push(at);
                    }
                    read.text
                });
            let text = match read {
                Ok(text) => text,
                Err(error) => {
                    let seen = self.files.entry(root.clone()).or_default();
                    seen.error = Some(format!("{error:#}"));
                    seen.text = None;
                    continue;
                }
            };
            let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
                let seen = self.files.entry(root.clone()).or_default();
                seen.text = None;
                seen.error = None;
                seen.missing = true;
                continue;
            };
            let seen = self.files.entry(root.clone()).or_default();
            seen.missing = false;
            let known_as = self.known_as.get(&root).cloned();
            if seen.text.as_deref() == Some(text.as_str())
                && seen.known_as == known_as
                && seen.error.is_none()
                && seen.checked.is_some()
            {
                continue;
            }
            // Checking resolves folders; do it only for a trusted file, or to
            // show an untrusted one's error.
            seen.known_as = known_as;
            match file::check(
                Path::new(&root),
                &text,
                master.as_deref(),
                seen.known_as.as_deref(),
            ) {
                Ok(checked) => {
                    seen.project = checked.project.clone();
                    seen.checked = Some(checked);
                    seen.error = None;
                }
                Err(error) => {
                    if seen.project.is_empty() {
                        seen.project = seen
                            .known_as
                            .clone()
                            .unwrap_or_else(|| vendetta_agents::agents::discovery::project(&root));
                    }
                    seen.error = Some(format!("{error:#}"));
                }
            }
            seen.text = Some(text);
        }
        *FETCHED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = fetched;
        // Files gone: none.
        let roots = self.roots.clone();
        self.files.retain(|root, _| roots.contains(root));
    }

    /// Schedules and bindings from each file.
    fn apply(&mut self, trust: &file::Trust) -> Result<()> {
        let mut wanted: BTreeMap<String, Option<Checked>> = BTreeMap::new();
        let mut invalid = BTreeSet::new();
        for (folder, seen) in &self.files {
            let trusted = trust.trusts(folder);
            let present = seen.text.is_some() || seen.error.is_some();
            let checked = if !trusted {
                None
            } else if seen.error.is_some() || seen.missing || !present {
                // An invalid, missing, or empty file changes nothing.
                invalid.insert(folder.clone());
                continue;
            } else {
                seen.checked.clone()
            };
            wanted.insert(folder.clone(), checked);
        }
        // Without a file: only folders with bindings or file schedules left.
        let store = bindings::store()?;
        let mut held: BTreeSet<String> = store
            .agents
            .iter()
            .map(|agent| agent.folder.clone())
            .collect();
        if let Ok(records) = vendetta_scheduler::records() {
            held.extend(
                records
                    .into_iter()
                    .filter_map(|record| record.schedule.source.map(|source| source.folder)),
            );
        }
        wanted.retain(|folder, checked| {
            checked.is_some() || held.contains(folder) || {
                self.files
                    .get(folder)
                    .is_some_and(|seen| seen.text.is_some())
            }
        });
        // A folder holding bindings or schedules that was never read (as
        // after a restart, its file gone) is a missing file: left as it is
        // while trusted.
        for folder in held.into_iter().filter(|folder| !invalid.contains(folder)) {
            if trust.trusts(&folder) && !wanted.contains_key(&folder) {
                continue;
            }
            wanted.entry(folder).or_insert(None);
        }
        for (folder, checked) in wanted {
            // Only what the owner approved applies: an id that left the
            // valid file loses its approval, and a new one waits for it.
            let checked = match checked {
                Some(checked) if trust.trusts(&folder) => {
                    let present = checked
                        .agents
                        .iter()
                        .map(|agent| file::item("agent", &agent.id))
                        .chain(checked.schedules.iter().filter_map(|schedule| {
                            Some(file::item("schedule", &schedule.source.as_ref()?.id))
                        }))
                        .chain(
                            checked
                                .workflows
                                .iter()
                                .map(|name| file::item("workflow", name)),
                        )
                        .collect();
                    file::keep_approvals(&folder, &present)?;
                    let approved = approved_only(checked, &file::trust()?);
                    let approved = self.as_approved(&folder, approved)?;
                    Some(self.with_workflows(&folder, approved))
                }
                other => other,
            };
            if let Some(seen) = self.files.get_mut(&folder) {
                seen.applied = checked.clone();
            }
            let schedules = checked
                .as_ref()
                .map(|checked| checked.schedules.clone())
                .unwrap_or_default();
            let seen = self.files.entry(folder.clone()).or_default();
            if seen.synced.as_ref() != Some(&schedules) {
                let desired = (!schedules.is_empty()).then(|| schedules.clone());
                match vendetta_scheduler::sync_file(&crate::scheduling::Worker, &folder, desired) {
                    Ok(_) => seen.synced = Some(schedules),
                    Err(error) => eprintln!("Project files: {folder}: schedules: {error:#}"),
                }
            }
            let trusted = trust.trusts(&folder);
            bind(&folder, checked.as_ref(), trusted, &places_for(&folder))?;
        }
        Ok(())
    }

    /// Starts, resumes, notes exits, and places teams.
    fn agents(
        &mut self,
        trust: &file::Trust,
        heartbeat: &vendetta_protocol::Heartbeat,
    ) -> Result<()> {
        let live = self.everyone();
        let store = bindings::current().map_err(anyhow::Error::msg)?;
        let now = Instant::now();
        // Whether this worker runs each folder's project's file, asked once a pass.
        let mut runs_here: HashMap<String, bool> = HashMap::new();
        while self
            .starts
            .front()
            .is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(60))
        {
            self.starts.pop_front();
        }
        let mut start: Option<(Declared, file::Agent, String)> = None;
        let mut idle: Vec<(Declared, Value, u64, bool)> = Vec::new();
        for declared in &store.agents {
            let key = (declared.folder.clone(), declared.id.clone());
            let found = live.iter().find(|agent| {
                ["conversation_key", "process_key"].iter().any(|field| {
                    agent[*field]
                        .as_str()
                        .is_some_and(|value| declared.names(value))
                })
            });
            if declared.superseded {
                // Kept, so the id taking it back resumes this conversation.
                continue;
            }
            if declared.untrusted || !trust.trusts(&declared.folder) {
                continue;
            }
            // Another worker runs its project's file now.
            if !*runs_here.entry(declared.folder.clone()).or_insert_with(|| {
                file::project_key(&declared.folder)
                    .is_none_or(|id| crate::projects::registry::store().runs_declared(&id))
            }) {
                continue;
            }
            // The file's agent, else (the file gone or invalid, as after a
            // restart) the binding's record, which only resumes.
            let Some((spec, project, from_file)) = self.spec_of(declared) else {
                continue;
            };
            if !from_file && declared.session_id.is_none() {
                continue;
            }
            // No place matches its `on`: it waits for one, the owner told once.
            if let Some(on) = spec
                .on
                .as_ref()
                .filter(|_| from_file && declared.place.is_none())
            {
                if self.waiting.insert(key.clone()) {
                    (self.alert)(
                        "Vendetta",
                        &format!(
                            "{} in {project} waits for a place: none matches on = {{ {} }}",
                            spec.name.as_deref().unwrap_or(&spec.id),
                            on.describe()
                        ),
                    );
                }
                continue;
            }
            self.waiting.remove(&key);
            let sandbox = self.away(declared);
            let run = self.runs.entry(key.clone()).or_default();
            let found = found.filter(|agent| {
                run.ended.is_none() || agent["process_key"].as_str() != run.ended.as_deref()
            });
            if let Some(agent) = found {
                run.exited = None;
                run.next = None;
                run.missing_since = None;
                if run.started.is_none() {
                    run.started = Some(now);
                }
                if run
                    .started
                    .is_some_and(|at| now.duration_since(at) >= QUICK)
                {
                    run.quick = 0;
                }
                record_live(declared, agent)?;
                match spec.idle_stop {
                    Some(timeout) if sandbox.is_none() => {
                        idle.push((declared.clone(), agent.clone(), timeout, spec.manager));
                    }
                    _ => run.idle = None,
                }
                continue;
            }
            if let Some((_, up)) = sandbox {
                // A stopped or unreachable sandbox's agents wait for it: nothing
                // there exits or starts, and nothing starts the sandbox.
                if !up {
                    run.missing_since = None;
                    continue;
                }
                if declared.process_key.is_some() && declared.starting.is_none() {
                    let since = *run.missing_since.get_or_insert(now);
                    if now.duration_since(since)
                        < vendetta_protocol::deadline("SANDBOX_GONE", SANDBOX_GONE)
                    {
                        continue;
                    }
                }
            } else if process_alive(declared.process_key.as_deref()) {
                // Not listed yet, or its host is restarting: not an exit.
                if declared.conversation_key.is_none()
                    && run
                        .started
                        .is_some_and(|at| now.duration_since(at) >= NAMED_WITHIN)
                {
                    run.note = Some("its provider named no conversation in time".into());
                }
                continue;
            }
            if declared.paused
                || declared.failed.is_some()
                || declared.starting.is_some()
                || declared.idle_stopped
            {
                run.started = None;
                run.idle = None;
                continue;
            }
            // It ran, but never named its conversation: a fresh start would
            // leave that one behind, so the owner decides.
            if declared.session_id.is_none() && declared.process_key.is_some() {
                run.started = None;
                fail(declared, "start_uncertain")?;
                continue;
            }
            // Gone: a quick exit counts toward a crash loop.
            if let Some(started) = run.started.take() {
                run.exited = Some(now);
                run.ended.clone_from(&declared.process_key);
                if now.duration_since(started) < QUICK {
                    run.quick += 1;
                } else {
                    run.quick = 0;
                }
                run.next = Some(now + backoff(run.quick));
                if run.quick >= CRASH_LOOP {
                    fail(declared, "crash_loop")?;
                    (self.alert)(
                        "Vendetta",
                        &format!(
                            "{} in {} keeps exiting; it is stopped until you start it again",
                            spec.name.as_deref().unwrap_or(&spec.id),
                            project
                        ),
                    );
                    continue;
                }
            }
            if run.next.is_some_and(|next| now < next) {
                continue;
            }
            // A member waits for its manager's start.
            if let Some(manager) = &spec.managed_by
                && store.agents.iter().any(|other| {
                    other.folder == declared.folder
                        && other.id == *manager
                        && other.active()
                        && other.starting.is_some()
                })
            {
                continue;
            }
            if start.is_none() && self.starts.len() < starts_per_minute() {
                start = Some((declared.clone(), spec, project));
            }
        }
        if let Some((declared, spec, project)) = start {
            self.starts.push_back(now);
            heartbeat.beat();
            self.started = true;
            self.launch(&declared, &spec, &project, &store, heartbeat)?;
            heartbeat.beat();
        }
        self.deliver_held(&live, &store, heartbeat);
        self.idle_stops(idle, &live, heartbeat)?;
        self.teams_and_names(heartbeat)?;
        Ok(())
    }

    /// Stops declared agents their file lets stop once idle for their
    /// timeout: idle as `close_idle_agent` judges it, its activity key
    /// unchanged all that time, and, for a manager, no member of its team
    /// at work. Each is checked every `IDLE_CHECK`.
    fn idle_stops(
        &mut self,
        candidates: Vec<(Declared, Value, u64, bool)>,
        live: &[Value],
        heartbeat: &vendetta_protocol::Heartbeat,
    ) -> Result<()> {
        if candidates.is_empty() {
            return Ok(());
        }
        let now = Instant::now();
        let every = if fast() {
            vendetta_protocol::scaled(Duration::from_secs(1))
        } else {
            IDLE_CHECK
        };
        let teams = vendetta_agents::agents::teams::current();
        let at_rest = |agent: &Value| agent["state"] == "idle" && agent["question_pending"] != true;
        for (declared, agent, timeout, manager) in candidates {
            // A delay of the file's, in a test's scaled time too.
            let timeout = vendetta_protocol::scaled(Duration::from_secs(timeout));
            let key = (declared.folder.clone(), declared.id.clone());
            // Idle as `close_idle_agent` judges it, a stale Mod's last known state too.
            let quiet = vendetta_agents::agents::listed::listed_quiet(&agent);
            // A manager stays while its team works: their updates go to it.
            let team_busy = manager
                && declared.key().is_some_and(|manager| {
                    teams.members(manager).iter().any(|member| {
                        live.iter().any(|agent| {
                            (agent["conversation_key"] == member.as_str()
                                || agent["process_key"] == member.as_str())
                                && !at_rest(agent)
                        })
                    })
                });
            // Just started, as a wake by a schedule, a prompt, or a team update
            // is: its idle time counts only once it has run for its timeout, so
            // the prompt that woke it lands before it can be stopped again.
            let young = agent["process_key"]
                .as_str()
                .and_then(vendetta_protocol::process_identity)
                .and_then(|(_, _, _, start)| vendetta_protocol::process::started_ms(start))
                .is_some_and(|started| {
                    chrono::Utc::now().timestamp_millis() - started < timeout.as_millis() as i64
                });
            let run = self.runs.entry(key.clone()).or_default();
            if !quiet || team_busy || young {
                run.idle = None;
                continue;
            }
            if run
                .idle_checked
                .is_some_and(|at| now.duration_since(at) < every)
            {
                continue;
            }
            run.idle_checked = Some(now);
            heartbeat.beat();
            let (control, _) = self.control()?;
            let listed = listed(control);
            let Some(id) = listed
                .iter()
                .find(|listed| listed["process_key"] == agent["process_key"])
                .and_then(|listed| listed["id"].as_str())
                .map(str::to_owned)
            else {
                continue;
            };
            let status = control.call("idle_agent_status", json!({"id": id}))?;
            let activity = status["activity_key"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let eligible = status["eligible"] == true && !activity.is_empty();
            let run = self.runs.entry(key.clone()).or_default();
            let since = match &run.idle {
                Some((held, since)) if eligible && *held == activity => *since,
                _ => {
                    run.idle = eligible.then_some((activity, now));
                    continue;
                }
            };
            if now.duration_since(since) < timeout
                || !vendetta_agents::agents::listed::stale_long_enough(
                    &agent,
                    timeout.as_millis() as i64,
                    chrono::Utc::now().timestamp_millis(),
                )
            {
                continue;
            }
            heartbeat.beat();
            let (control, _) = self.control()?;
            let closed = control.close_idle_declared(&id, &activity);
            heartbeat.beat();
            let run = self.runs.entry(key).or_default();
            run.idle = None;
            match closed {
                Ok(closed) if closed.terminated => {
                    // Not an exit: nothing counts toward a crash loop.
                    run.started = None;
                    eprintln!(
                        "Project files: {} {}: stopped while idle",
                        declared.folder, declared.id
                    );
                }
                Ok(_) => {}
                Err(error) => eprintln!(
                    "Project files: {} {}: idle stop: {error:#}",
                    declared.folder, declared.id
                ),
            }
        }
        Ok(())
    }

    /// Gives team updates held for a woken manager once it takes input,
    /// each batch once: a refused one is not tried again, as the relay's.
    fn deliver_held(
        &mut self,
        live: &[Value],
        store: &bindings::Store,
        heartbeat: &vendetta_protocol::Heartbeat,
    ) {
        let held = std::mem::take(&mut *bindings::HELD.lock().unwrap());
        let mut keep = Vec::new();
        for entry in held {
            let Some(binding) = store.agents.iter().find(|agent| {
                agent.folder == entry.folder && agent.id == entry.id && agent.active()
            }) else {
                continue;
            };
            let gone = binding.paused || binding.failed.is_some();
            let ready = live.iter().any(|agent| {
                ["conversation_key", "process_key"].iter().any(|field| {
                    agent[*field]
                        .as_str()
                        .is_some_and(|value| binding.names(value))
                }) && matches!(agent["state"].as_str(), Some("idle" | "input"))
                    && agent["question_pending"] != true
            });
            let Some(manager) = binding.conversation_key().filter(|_| ready && !gone) else {
                if !gone && entry.since.elapsed() < HELD_FOR {
                    keep.push(entry);
                } else {
                    eprintln!(
                        "Project files: {} {}: {} team updates not given: it did not take input",
                        entry.folder,
                        entry.id,
                        entry.updates.len()
                    );
                }
                continue;
            };
            // The newest that fit in one prompt, oldest first.
            let mut text = String::new();
            for update in entry.updates.iter().rev() {
                if text.len() + update.len() + 2 > MAX_HELD_TEXT {
                    break;
                }
                text = if text.is_empty() {
                    update.clone()
                } else {
                    format!("{update}\n\n{text}")
                };
            }
            let manager = manager.to_owned();
            heartbeat.beat();
            let refused = match self.control() {
                Ok((control, _)) => control.tell_team_update(&manager, &text),
                Err(error) => Some(format!("{error:#}")),
            };
            heartbeat.beat();
            if let Some(reason) = refused {
                eprintln!(
                    "Project files: {} {}: held team updates not taken: {reason}",
                    entry.folder, entry.id
                );
            }
        }
        if !keep.is_empty() {
            let mut held = bindings::HELD.lock().unwrap();
            for entry in keep.into_iter().rev() {
                match held
                    .iter_mut()
                    .find(|held| held.folder == entry.folder && held.id == entry.id)
                {
                    Some(newer) => {
                        let mut updates = entry.updates;
                        updates.append(&mut newer.updates);
                        let over = updates.len().saturating_sub(bindings::MAX_HELD);
                        updates.drain(..over);
                        newer.updates = updates;
                        newer.since = entry.since;
                    }
                    None => held.insert(0, entry),
                }
            }
        }
    }

    /// Starts one declared agent: fresh, or its conversation resumed.
    fn launch(
        &mut self,
        declared: &Declared,
        spec: &file::Agent,
        project: &str,
        store: &bindings::Store,
        heartbeat: &vendetta_protocol::Heartbeat,
    ) -> Result<()> {
        let key = (declared.folder.clone(), declared.id.clone());
        let (folder, id) = key.clone();
        let worker = self.worker_place(declared);
        let sandbox = self.away(declared).map(|(name, _)| name);
        // Its folder is checked at every launch, not only when the file
        // changes; a sandbox's clone only by its path, never opened here.
        let inside = match &sandbox {
            Some(_) => file::inside_by_path(declared.root(), &declared.cwd),
            None => file::still_inside(declared.root(), &declared.cwd),
        };
        if let Err(error) = inside {
            let run = self.runs.entry(key).or_default();
            run.note = Some(format!("{error:#}"));
            run.quick += 1;
            run.next = Some(Instant::now() + backoff(run.quick));
            return Ok(());
        }
        // The fence, set only while it is as this pass saw it: an owner who
        // paused or deleted it since wins. Until it clears, its outcome is unknown.
        let Some(declared) = bindings::update(|store| {
            // Trust and approval as they are now, not as the pass saw them.
            let trust = file::trust()?;
            Ok(claim_start(
                store,
                declared,
                chrono::Utc::now().timestamp_millis(),
                &trust,
            ))
        })?
        else {
            return Ok(());
        };
        let declared = &declared;
        let claimed = declared.starting.expect("claimed");
        // In the checkout its place has, as it was bound.
        let placed = file::Agent {
            cwd: declared.cwd.clone(),
            ..spec.clone()
        };
        let spec = &placed;
        let choice = choice_for(spec, store, &declared.folder, project);
        let result = match (&declared.session_id, &sandbox) {
            (Some(_), Some(place)) if worker.is_some() => {
                self.resume_elsewhere(declared, spec, place, heartbeat)
            }
            (None, Some(place)) if worker.is_some() => self.fresh_elsewhere(
                spec,
                project,
                place,
                &choice,
                heartbeat,
                &(folder.clone(), id.clone(), claimed),
            ),
            (Some(_), Some(sandbox)) => self.resume_in_sandbox(declared, spec, sandbox, heartbeat),
            (None, Some(sandbox)) => self.fresh_in_sandbox(
                spec,
                sandbox,
                &choice,
                heartbeat,
                &(folder.clone(), id.clone(), claimed),
            ),
            (Some(session), None) => {
                self.resume(declared, spec, project, &choice, session, heartbeat)
            }
            (None, None) => {
                let manager = manager_key(spec, store, &declared.folder);
                self.fresh(
                    spec,
                    project,
                    &choice,
                    manager.as_deref(),
                    heartbeat,
                    &(folder.clone(), id.clone(), claimed),
                )
            }
        };
        let run = self.runs.entry(key).or_default();
        // The owner paused it while it started: their stop wins, and what
        // the start found or failed at is moot. Only its fence clears.
        let claim = (folder.clone(), id.clone(), claimed);
        if result.is_err() && stopped_while_starting(&claim) {
            bindings::update(|store| {
                if let Some(agent) = claimed_binding(store, &folder, &id, claimed) {
                    agent.starting = None;
                }
                Ok(())
            })?;
            return Ok(());
        }
        match result {
            Ok(Started {
                process_key,
                conversation_key,
                session_id,
                note,
            }) => {
                run.started = Some(Instant::now());
                run.missing_since = None;
                run.note = note;
                record_found(
                    &(folder.clone(), id.clone(), claimed),
                    &process_key,
                    &conversation_key,
                    session_id.as_deref(),
                    true,
                )?;
            }
            Err(Failed::Uncertain(error)) => {
                eprintln!("Project files: {folder} {id}: start uncertain: {error:#}");
                fail_keys(
                    &folder,
                    &id,
                    "start_uncertain",
                    Some(format!(
                        "the launch may have started it ({error:#}); check, then start it again"
                    )),
                )?;
                (self.alert)(
                    "Vendetta",
                    &format!(
                        "{} in {project} may have started; check it, then start it again",
                        spec.name.as_deref().unwrap_or(&spec.id)
                    ),
                );
            }
            Err(Failed::Gone(error)) => {
                eprintln!("Project files: {folder} {id}: conversation gone: {error:#}");
                bindings::conversation_gone(&folder, &id, claimed, &format!("{error:#}"))?;
                (self.alert)(
                    "Vendetta",
                    &format!(
                        "{}'s conversation in {project} is gone from its sandbox; start it again for a fresh one",
                        spec.name.as_deref().unwrap_or(&spec.id)
                    ),
                );
            }
            Err(Failed::Certain(error)) => {
                eprintln!("Project files: {folder} {id}: start failed: {error:#}");
                run.note = Some(format!("{error:#}").chars().take(300).collect());
                run.quick += 1;
                run.next = Some(Instant::now() + backoff(run.quick));
                bindings::update(|store| {
                    if let Some(agent) = claimed_binding(store, &folder, &id, claimed) {
                        agent.starting = None;
                    }
                    Ok(())
                })?;
                if run.quick >= CRASH_LOOP {
                    fail_keys(&folder, &id, "crash_loop", run.note.clone())?;
                    (self.alert)(
                        "Vendetta",
                        &format!(
                            "{} in {project} keeps failing to start; it is stopped until you start it again",
                            spec.name.as_deref().unwrap_or(&spec.id)
                        ),
                    );
                }
            }
        }
        Ok(())
    }

    fn fresh(
        &mut self,
        spec: &file::Agent,
        project: &str,
        choice: &vendetta_agents::agents::harnesses::Choice,
        manager: Option<&str>,
        heartbeat: &vendetta_protocol::Heartbeat,
        claim: &(String, String, i64),
    ) -> std::result::Result<Started, Failed> {
        // What would fail before the host is asked to launch, checked first:
        // any error after that may have started it.
        vendetta_agents::agents::harnesses::program(&spec.provider, Path::new(&spec.cwd))
            .map_err(Failed::Certain)?;
        let (control, _) = self.control().map_err(Failed::Certain)?;
        let args = create_args(spec, project, choice);
        // In its manager's team from the start, so a sub-manager's brief names it.
        let created = match manager {
            Some(manager) => control.create_for(manager, args),
            None => control.call("create_agent", args),
        };
        let receipt = created.map_err(Failed::Uncertain)?;
        heartbeat.beat();
        // One bounded wait: for its process, or with a brief to send, for it
        // to take input. Each step below beats the heartbeat.
        let briefing = (!spec.manager).then_some(spec.brief.as_ref()).flatten();
        let found = await_agent(control, &receipt, &spec.provider, false, claim, heartbeat)
            .map_err(|error| never_showed(false, error))?;
        // Its keys, as soon as they are known: one that exits before its
        // session is named is then never taken for one never started.
        let session = found.session_id.clone().or_else(|| {
            receipt["conversation_key"]
                .as_str()
                .and_then(vendetta_scheduler::conversation_of)
                .map(|(_, session)| session.to_owned())
        });
        let _ = record_found(
            claim,
            &found.process_key,
            &found.conversation_key,
            session.as_deref(),
            false,
        );
        let mut note = None;
        if spec.manager {
            if receipt["briefed"] == false {
                note = receipt["brief_error"].as_str().map(str::to_owned);
            }
        } else if let Some(brief) = briefing {
            // Its first prompt, once it takes input.
            match await_agent(control, &receipt, &spec.provider, true, claim, heartbeat) {
                Ok(ready) => {
                    heartbeat.beat();
                    note = brief_note(control.send_as_worker(&ready.id, brief, "Project brief"));
                    heartbeat.beat();
                    return Ok(ready.started(note));
                }
                Err(error) => note = Some(format!("its brief was not sent: {error:#}")),
            }
        }
        Ok(found.started(note))
    }

    fn resume(
        &mut self,
        declared: &Declared,
        spec: &file::Agent,
        project: &str,
        choice: &vendetta_agents::agents::harnesses::Choice,
        session: &str,
        heartbeat: &vendetta_protocol::Heartbeat,
    ) -> std::result::Result<Started, Failed> {
        let (control, host) = self.control().map_err(Failed::Certain)?;
        let receipt = vendetta_agents::agents::launch::declared(
            &*host,
            &spec.provider,
            &declared.cwd,
            project,
            choice,
            session,
        )
        .map_err(|error| {
            if error.is::<vendetta_scheduler::DispatchUncertain>() {
                Failed::Uncertain(error)
            } else {
                Failed::Certain(error)
            }
        })?;
        let target = receipt.target.clone();
        let (_, rest) = target.split_once(':').unwrap_or_default();
        let (_, pane) = rest.split_once('.').unwrap_or_default();
        let receipt = json!({"pane": pane, "server_key": receipt.server_key});
        heartbeat.beat();
        let mut found = await_agent(
            control,
            &receipt,
            &spec.provider,
            false,
            &claim_of(declared),
            heartbeat,
        )
        .map_err(|error| never_showed(true, error))?;
        found.session_id = found.session_id.or_else(|| Some(session.to_owned()));
        Ok(found.started(None))
    }

    /// A first start in a sandbox project's sandbox, through its routing:
    /// as [`Self::fresh`], its team placed after it shows.
    fn fresh_in_sandbox(
        &mut self,
        spec: &file::Agent,
        sandbox: &str,
        choice: &vendetta_agents::agents::harnesses::Choice,
        heartbeat: &vendetta_protocol::Heartbeat,
        claim: &(String, String, i64),
    ) -> std::result::Result<Started, Failed> {
        let control = self.routed().map_err(Failed::Certain)?;
        let receipt = control
            .call("create_agent", create_args(spec, sandbox, choice))
            .map_err(sandbox_failure)?;
        heartbeat.beat();
        let pane = receipt["sandbox"]["pane"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if pane.is_empty() {
            return Err(Failed::Uncertain(anyhow::anyhow!(
                "The sandbox's launch named no pane"
            )));
        }
        let provider = &spec.provider;
        let ours = |agent: &Value| {
            agent["sandbox"]["name"] == sandbox
                && agent["sandbox"]["pane"] == pane.as_str()
                && agent["provider"] == provider.as_str()
        };
        let found = await_listed(
            control,
            &ours,
            false,
            false,
            SANDBOX_STARTUP,
            claim,
            heartbeat,
        )
        .map_err(|error| never_showed(false, error))?;
        let _ = record_found(
            claim,
            &found.process_key,
            &found.conversation_key,
            found.session_id.as_deref(),
            false,
        );
        let mut note = None;
        if spec.manager {
            if receipt["briefed"] == false {
                note = receipt["brief_error"].as_str().map(str::to_owned);
            }
        } else if let Some(brief) = &spec.brief {
            match await_listed(
                control,
                &ours,
                true,
                false,
                SANDBOX_STARTUP,
                claim,
                heartbeat,
            ) {
                Ok(ready) => {
                    heartbeat.beat();
                    note = brief_note(control.send_as_worker(&ready.id, brief, "Project brief"));
                    heartbeat.beat();
                    return Ok(ready.started(note));
                }
                Err(error) => note = Some(format!("its brief was not sent: {error:#}")),
            }
        }
        Ok(found.started(note))
    }

    /// A first start on another worker's place (`WORKER` or
    /// `WORKER/SANDBOX`), through the coordinator: as [`Self::fresh`], found
    /// by its pane in the fleet's listing.
    fn fresh_elsewhere(
        &mut self,
        spec: &file::Agent,
        project: &str,
        place: &str,
        choice: &vendetta_agents::agents::harnesses::Choice,
        heartbeat: &vendetta_protocol::Heartbeat,
        claim: &(String, String, i64),
    ) -> std::result::Result<Started, Failed> {
        let control = self.routed().map_err(Failed::Certain)?;
        let mut args = create_args(spec, project, choice);
        args["place"] = json!(place);
        let receipt = control
            .call("create_agent", args)
            .map_err(sandbox_failure)?;
        heartbeat.beat();
        let worker = place.split('/').next().unwrap_or_default().to_owned();
        let pane = receipt["pane"]
            .as_str()
            .or_else(|| receipt["sandbox"]["pane"].as_str())
            .unwrap_or_default()
            .to_owned();
        if pane.is_empty() {
            return Err(Failed::Uncertain(anyhow::anyhow!(
                "The launch on {place} named no pane"
            )));
        }
        let provider = &spec.provider;
        let ours = |agent: &Value| {
            agent["worker"]["name"] == worker.as_str()
                && (agent["worker"]["pane"] == pane.as_str()
                    || agent["sandbox"]["pane"] == pane.as_str())
                && agent["provider"] == provider.as_str()
        };
        let found = await_listed(
            control,
            &ours,
            false,
            false,
            SANDBOX_STARTUP,
            claim,
            heartbeat,
        )
        .map_err(|error| never_showed(false, error))?;
        let _ = record_found(
            claim,
            &found.process_key,
            &found.conversation_key,
            found.session_id.as_deref(),
            false,
        );
        let mut note = None;
        if let Some(brief) = spec.brief.as_ref().filter(|_| !spec.manager) {
            match await_listed(
                control,
                &ours,
                true,
                false,
                SANDBOX_STARTUP,
                claim,
                heartbeat,
            ) {
                Ok(ready) => {
                    heartbeat.beat();
                    note = brief_note(control.send_as_worker(&ready.id, brief, "Project brief"));
                    heartbeat.beat();
                    return Ok(ready.started(note));
                }
                Err(error) => note = Some(format!("its brief was not sent: {error:#}")),
            }
        }
        Ok(found.started(note))
    }

    /// Resumes a declared agent's conversation on the other worker it ran
    /// on, through the coordinator. One no longer in the fleet's history
    /// while that worker is listed is gone.
    fn resume_elsewhere(
        &mut self,
        declared: &Declared,
        spec: &file::Agent,
        place: &str,
        heartbeat: &vendetta_protocol::Heartbeat,
    ) -> std::result::Result<Started, Failed> {
        let conversation = declared
            .conversation_key
            .clone()
            .context("No conversation recorded to resume")
            .map_err(Failed::Certain)?;
        let worker = place.split('/').next().unwrap_or_default().to_owned();
        let control = self.routed().map_err(Failed::Certain)?;
        // Asked of its worker by key, which finds one of any age while its
        // transcript is kept: a listing holds only each worker's newest
        // journals of the week. A worker that cannot be asked fails the call.
        let history = control
            .call("list_history", json!({"conversation_key": conversation}))
            .map_err(|error| {
                Failed::Certain(anyhow::anyhow!(
                    "{worker}'s history cannot be read now: {error:#}"
                ))
            })?;
        let Some(entry) = history["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["conversation_key"] == conversation.as_str())
            .cloned()
        else {
            return Err(Failed::Gone(anyhow::anyhow!(
                "its conversation is no longer in {worker}'s history"
            )));
        };
        let id = entry["id"].as_str().unwrap_or_default().to_owned();
        control
            .call("resume_agent", json!({"id": id}))
            .map_err(sandbox_failure)?;
        heartbeat.beat();
        let provider = &spec.provider;
        let mut found = await_listed(
            control,
            &|agent| {
                agent["conversation_key"] == conversation.as_str()
                    && agent["provider"] == provider.as_str()
            },
            false,
            false,
            SANDBOX_STARTUP,
            &claim_of(declared),
            heartbeat,
        )
        .map_err(|error| never_showed(true, error))?;
        found.session_id = found.session_id.or_else(|| declared.session_id.clone());
        Ok(found.started(None))
    }

    /// Resumes a declared agent's conversation in its sandbox, whose own
    /// resume journal refuses while anything there runs it. One no longer in
    /// the sandbox's history is gone: the owner decides on a fresh one.
    fn resume_in_sandbox(
        &mut self,
        declared: &Declared,
        spec: &file::Agent,
        sandbox: &str,
        heartbeat: &vendetta_protocol::Heartbeat,
    ) -> std::result::Result<Started, Failed> {
        let conversation = declared
            .conversation_key
            .clone()
            .context("No conversation recorded to resume")
            .map_err(Failed::Certain)?;
        // Only the running sandbox, asked for this conversation, says it is
        // gone: its listing holds only its newest journals of the week, while
        // it resumes one of any age whose transcript it keeps.
        let link = vendetta_people::people::sandboxes::link::links()
            .and_then(|links| links.get(sandbox))
            .filter(|link| link.known().state == Some(vendetta_protocol::SandboxState::Running))
            .ok_or_else(|| Failed::Certain(anyhow::anyhow!("{sandbox} is not running")))?;
        let inner = vendetta_protocol::sandbox_identity(&conversation)
            .filter(|(name, _)| *name == sandbox)
            .map(|(_, inner)| inner.to_owned())
            .context("Its conversation is not one of its sandbox's")
            .map_err(Failed::Certain)?;
        let kept = link
            .call(
                "list_history",
                json!({"conversation_key": inner}),
                SANDBOX_HISTORY_CALL,
            )
            .map_err(Failed::Certain)?;
        let listed = |history: &Value, key: &str| {
            history["entries"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|entry| entry["conversation_key"] == key)
                .cloned()
        };
        if listed(&kept, &inner).is_none() {
            return Err(Failed::Gone(anyhow::anyhow!(
                "its conversation is no longer in {sandbox}'s history"
            )));
        }
        let control = self.routed().map_err(Failed::Certain)?;
        let history = control
            .call("list_history", json!({"conversation_key": conversation}))
            .map_err(Failed::Certain)?;
        let entry = listed(&history, &conversation)
            .context("The host does not list its conversation yet")
            .map_err(Failed::Certain)?;
        let id = entry["id"].as_str().unwrap_or_default().to_owned();
        control
            .call("resume_agent", json!({"id": id}))
            .map_err(sandbox_failure)?;
        heartbeat.beat();
        let provider = &spec.provider;
        let mut found = await_listed(
            control,
            &|agent| {
                agent["conversation_key"] == conversation.as_str()
                    && agent["provider"] == provider.as_str()
            },
            false,
            false,
            SANDBOX_STARTUP,
            &claim_of(declared),
            heartbeat,
        )
        .map_err(|error| never_showed(true, error))?;
        found.session_id = found.session_id.or_else(|| declared.session_id.clone());
        Ok(found.started(None))
    }

    /// Members in their declared managers' teams, and names as the file gives them.
    fn teams_and_names(&mut self, heartbeat: &vendetta_protocol::Heartbeat) -> Result<()> {
        let store = bindings::store()?;
        let teams = vendetta_agents::agents::teams::current();
        let names = vendetta_agents::agents::names::current();
        for declared in store.agents.iter().filter(|agent| agent.active()) {
            let Some(key) = declared.key().map(str::to_owned) else {
                continue;
            };
            let Some((spec, _, _)) = self.spec_of(declared) else {
                continue;
            };
            // A sandbox's teams and names are its own worker's, reached
            // through its routing while it runs.
            let sandbox = self.view.of(declared.root()).map(|(_, up)| up);
            if sandbox == Some(false) {
                continue;
            }
            let in_sandbox = sandbox.is_some();
            let run_key = (declared.folder.clone(), declared.id.clone());
            // Its name, from the file.
            if let Some(name) = &spec.name
                && (in_sandbox || names.get(&key) != Some(name))
                && self.runs.get(&run_key).and_then(|run| run.named.as_ref())
                    != Some(&(key.clone(), name.clone()))
                && if in_sandbox {
                    // Straight to its sandbox: the routing refuses renaming
                    // a declared agent to everyone else.
                    vendetta_people::people::sandboxes::project_file::rename(&key, name).is_ok()
                } else {
                    vendetta_agents::agents::names::set(&key, name).is_ok()
                }
            {
                self.runs.entry(run_key.clone()).or_default().named =
                    Some((key.clone(), name.clone()));
            }
            let manager_key = spec.managed_by.as_ref().and_then(|manager| {
                store
                    .agents
                    .iter()
                    .find(|agent| {
                        agent.folder == declared.folder && agent.id == *manager && agent.active()
                    })
                    .and_then(|agent| agent.key().map(str::to_owned))
            });
            let current: Vec<String> = if in_sandbox {
                self.view.managers_of(&key).to_vec()
            } else {
                teams
                    .managers_of(&key)
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            };
            // A declared manager the file no longer pairs it with: out of
            // that team. Managers the owner added stay.
            let dropped: Vec<String> = current
                .iter()
                .filter(|manager| Some(*manager) != manager_key.as_ref())
                .filter(|manager| {
                    store.agents.iter().any(|agent| {
                        agent.folder == declared.folder && agent.active() && agent.names(manager)
                    })
                })
                .cloned()
                .collect();
            if !dropped.is_empty() {
                let control = if in_sandbox {
                    self.routed()?
                } else {
                    self.control()?.0
                };
                for manager in dropped {
                    let _ = vendetta_agents::agents::handle::request(
                        control,
                        &vendetta_protocol::rpc::teams::ReleaseAgents {
                            agents: vec![key.clone()],
                            manager: Some(manager),
                        },
                    );
                }
            }
            if let Some(manager) = manager_key
                && !current.contains(&manager)
            {
                let pair = (manager.clone(), key.clone());
                let run = self.runs.entry(run_key).or_default();
                if run.team_tried.as_ref() == Some(&pair) {
                    continue;
                }
                run.team_tried = Some(pair);
                heartbeat.beat();
                let control = if in_sandbox {
                    self.routed()?
                } else {
                    self.control()?.0
                };
                let note = place_in_team(control, &manager, &key)
                    .err()
                    .map(|error| format!("team: {error:#}"));
                self.runs
                    .entry((declared.folder.clone(), declared.id.clone()))
                    .or_default()
                    .note = note;
            }
        }
        Ok(())
    }

    /// A binding's agent and project: from its file while that is valid,
    /// else as the binding recorded it; and whether it came from the file.
    fn spec_of(&self, declared: &Declared) -> Option<(file::Agent, String, bool)> {
        let checked = self
            .files
            .get(&declared.folder)
            .filter(|seen| seen.error.is_none() && !seen.missing)
            .and_then(|seen| seen.applied.as_ref().or(seen.checked.as_ref()));
        let approved = self
            .last_trust
            .as_ref()
            .is_some_and(|trust| trust.approves(&declared.folder, "agent", &declared.id));
        match checked {
            Some(checked) if approved => checked
                .agents
                .iter()
                .find(|agent| agent.id == declared.id)
                .map(|agent| (agent.clone(), checked.project.clone(), true)),
            Some(_) => None,
            None => file::recorded(declared).map(|(agent, project)| (agent, project, false)),
        }
    }

    /// Whether `folder` is a sandbox project shared with another person:
    /// then every change to its file waits for the owner.
    fn shared(&self, folder: &str) -> bool {
        self.view.of(folder).is_some_and(|(sandbox, _)| {
            vendetta_people::people::peers::shares::current()
                .shares
                .iter()
                .any(|share| share.project == sandbox)
        })
    }

    /// The approved part of a trusted folder's file at the versions that
    /// apply. Unshared, every approved item applies as it reads now, which
    /// becomes its version. Shared, a changed item keeps its last approved
    /// version (an agent as its binding recorded it, a schedule as last
    /// synced) until the owner approves the change; one with no version yet
    /// takes the one it has now.
    fn as_approved(&self, folder: &str, mut checked: Checked) -> Result<Checked> {
        let Some(text) = self.files.get(folder).and_then(|seen| seen.text.clone()) else {
            return Ok(checked);
        };
        let versions = file::versions_in(&text);
        let trust = file::trust()?;
        let shared = self.shared(folder);
        let is_new = |item: &str| {
            versions
                .get(item)
                .is_some_and(|now| trust.version(folder, item) != Some(now.as_str()))
        };
        let unversioned = |item: &str| trust.version(folder, item).is_none();
        let record: Vec<String> = versions
            .keys()
            .filter(|item| is_new(item) && (!shared || unversioned(item)))
            .cloned()
            .collect();
        if !record.is_empty() {
            file::approve_versions(folder, &versions, |item| record.iter().any(|r| r == item))?;
        }
        if !shared {
            return Ok(checked);
        }
        let changed = |item: &str| is_new(item) && !unversioned(item);
        let store = bindings::store()?;
        checked.agents = std::mem::take(&mut checked.agents)
            .into_iter()
            .filter_map(|agent| {
                if !changed(&file::item("agent", &agent.id)) {
                    return Some(agent);
                }
                store
                    .agents
                    .iter()
                    .find(|bound| {
                        bound.folder == folder && bound.id == agent.id && !bound.superseded
                    })
                    .and_then(file::recorded)
                    .map(|(recorded, _)| recorded)
            })
            .collect();
        let synced = self
            .files
            .get(folder)
            .and_then(|seen| seen.synced.clone())
            .unwrap_or_default();
        checked.schedules = std::mem::take(&mut checked.schedules)
            .into_iter()
            .filter_map(|schedule| {
                let id = schedule.source.as_ref()?.id.clone();
                if !changed(&file::item("schedule", &id)) {
                    return Some(schedule);
                }
                synced
                    .iter()
                    .find(|old| old.source.as_ref().is_some_and(|source| source.id == id))
                    .cloned()
            })
            .collect();
        Ok(checked)
    }

    /// A trusted file's project with what the workflows that apply there
    /// declare, as `NAME.ID`: one that does not check there adds nothing,
    /// and the file's note says why.
    fn with_workflows(&mut self, folder: &str, mut checked: Checked) -> Checked {
        let mut projects = vec![checked.project.clone()];
        projects.extend(
            file::project_key(folder).and_then(|id| crate::projects::registry::name_of(&id)),
        );
        let projects: Vec<&str> = projects.iter().map(String::as_str).collect();
        let master = self.master();
        let mut problems = Vec::new();
        for declares in crate::workflows::resolve::declares(&projects, &checked.workflows) {
            match file::check_workflow(
                Path::new(folder),
                &checked.project,
                master.as_deref(),
                &declares.name,
                &declares.agents,
                &declares.schedules,
            ) {
                Ok((agents, schedules)) => {
                    checked.agents.extend(agents);
                    checked.schedules.extend(schedules);
                }
                Err(error) => problems.push(format!("workflow {}: {error:#}", declares.name)),
            }
        }
        if let Some(seen) = self.files.get_mut(folder) {
            seen.workflow_note = (!problems.is_empty()).then(|| problems.join("; "));
        }
        checked
    }

    /// Tells each running sandbox which of its agents its project file
    /// declares, when that changed and every [`TELL_AGAIN`], as its worker
    /// keeps that in memory only.
    fn tell_sandboxes(&mut self) {
        let Ok(store) = bindings::current() else {
            return;
        };
        let now = Instant::now();
        let running: Vec<(String, String)> = self
            .view
            .sandboxes()
            .filter(|(_, _, up)| *up)
            .map(|(folder, name, _)| (folder.to_owned(), name.to_owned()))
            .collect();
        for (folder, name) in running {
            let keys = declared_in(&store, &folder, &name);
            let due = match self.told.get(&name) {
                Some((sent, at)) => *sent != keys || now.duration_since(*at) >= TELL_AGAIN,
                None => !keys.is_empty(),
            };
            if !due {
                continue;
            }
            if let Some(link) =
                vendetta_people::people::sandboxes::link::links().and_then(|links| links.get(&name))
                && let Err(error) =
                    vendetta_people::people::sandboxes::project_file::tell_declared(&link, &keys)
            {
                eprintln!("Project files: {name}: declared agents not told: {error:#}");
            }
            // Tried: again once due, whatever came of it.
            self.told.insert(name, (keys, now));
        }
    }

    /// The host's agents and the running sandboxes'.
    fn everyone(&self) -> Vec<Value> {
        let mut live: Vec<Value> = self.live.as_deref().cloned().unwrap_or_default();
        live.extend(self.view.live.iter().cloned());
        live.extend(self.fleet_live.iter().cloned());
        live
    }

    /// With a coordinator, bindings move with their project: those of a
    /// project this worker runs, and has none of, are taken up from the
    /// coordinator's, under this worker's root; those of one another worker
    /// runs now, which the coordinator holds, are dropped here (their agents
    /// run on, that worker's to keep); and each changed one is sent up.
    fn hand_over(&mut self, heartbeat: &vendetta_protocol::Heartbeat) {
        let Some(me_id) = vendetta_base::enrollment::worker_id() else {
            return;
        };
        let me = crate::projects::registry::me();
        if me.is_empty() {
            return;
        }
        let projects = crate::projects::registry::store();
        let shared = crate::projects::registry::bindings();
        let fleet: HashSet<String> = crate::projects::registry::fleet_places()
            .into_iter()
            .map(|place| place.place)
            .collect();
        // Asked once a project: its many checkouts and worktrees share it.
        let runs: std::cell::RefCell<HashMap<String, bool>> = Default::default();
        let runs_declared = |id: &str| {
            *runs
                .borrow_mut()
                .entry(id.to_owned())
                .or_insert_with(|| projects.runs_declared(id))
        };
        let roots: HashMap<String, String> = self
            .roots
            .iter()
            .filter_map(|root| Some((file::project_key(root)?, root.clone())))
            .filter(|(id, _)| runs_declared(id))
            .collect();
        let held = |id: &str| -> Vec<Value> {
            shared
                .get(id)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        let mut sends: Vec<(String, Vec<Value>)> = Vec::new();
        let handed = bindings::update(|store| {
            let key_of = |declared: &Declared| file::project_key(&declared.folder);
            store.agents.retain(|declared| match key_of(declared) {
                Some(id) => {
                    roots.contains_key(&id) || !shared.contains_key(&id) || runs_declared(&id)
                }
                None => true,
            });
            for (id, root) in &roots {
                if store
                    .agents
                    .iter()
                    .any(|declared| key_of(declared).as_deref() == Some(id))
                {
                    continue;
                }
                let taken: Vec<Declared> = held(id)
                    .into_iter()
                    .filter_map(|agent| taken_binding(agent, root, &me_id, &me))
                    .collect();
                store.agents.extend(taken);
            }
            for id in roots.keys() {
                let mine: Vec<Value> = store
                    .agents
                    .iter()
                    .filter(|declared| key_of(declared).as_deref() == Some(id))
                    .filter_map(|declared| shared_binding(declared, &me_id, &me, &fleet))
                    .collect();
                if mine != held(id) {
                    sends.push((id.clone(), mine));
                }
            }
            Ok(())
        });
        if let Err(error) = handed {
            eprintln!("Project files: bindings not handed over: {error:#}");
            return;
        }
        for (id, agents) in sends {
            if !vendetta_base::link::linked() {
                break;
            }
            heartbeat.beat();
            if let Err(error) = crate::projects::registry::share_bindings(&id, agents) {
                eprintln!("Project files: bindings of {id} not sent: {error:#}");
            }
        }
    }

    /// The other workers' places, and while an agent of ours is placed on
    /// one, their agents as the fleet lists them.
    fn fleet_pass(&mut self) {
        self.fleet = crate::projects::registry::fleet_places()
            .into_iter()
            .map(|place| place.place)
            .collect();
        self.fleet_live.clear();
        let placed = !self.fleet.is_empty()
            && bindings::current().is_ok_and(|store| {
                store.agents.iter().any(|agent| {
                    agent.active()
                        && agent
                            .place
                            .as_ref()
                            .is_some_and(|placed| self.fleet.contains(&placed.place))
                })
            });
        if !placed || !vendetta_base::link::linked() {
            return;
        }
        if let Ok(control) = self.routed() {
            self.fleet_live = listed(control)
                .into_iter()
                .filter(|agent| agent.get("worker").is_some())
                .collect();
        }
    }

    /// The other worker a declared agent is placed on, by its place name.
    fn worker_place(&self, declared: &Declared) -> Option<String> {
        declared
            .place
            .as_ref()
            .filter(|placed| self.fleet.contains(&placed.place))
            .map(|placed| placed.place.clone())
    }

    /// Where a declared agent runs away from this worker's host: a sandbox
    /// or another worker, and whether it can be reached now.
    fn away(&self, declared: &Declared) -> Option<(String, bool)> {
        if let Some(place) = self.worker_place(declared) {
            return Some((place, vendetta_base::link::linked()));
        }
        self.view
            .of(declared.root())
            .map(|(name, up)| (name.to_owned(), up))
    }

    /// Where `folder`'s repository's default branch is, read again with the files.
    fn default_ref(&self, folder: &str) -> Option<crate::projects::branch::DefaultRef> {
        self.refs
            .borrow_mut()
            .entry(folder.to_owned())
            .or_insert_with(|| {
                let repository =
                    vendetta_base::project_identity::root(&file::repository_of(folder))?;
                crate::projects::branch::default_ref(&repository.common)
            })
            .clone()
    }

    fn publish(&self, trust: &file::Trust) {
        let store = bindings::current().unwrap_or_default();
        let live = self.everyone();
        let mut files = Vec::new();
        for (folder, seen) in &self.files {
            let bound = store.agents.iter().any(|agent| agent.folder == *folder);
            if seen.text.is_none() && seen.error.is_none() && !(seen.missing && bound) {
                continue;
            }
            let trusted = trust.trusts(folder);
            let state = if !trusted {
                "untrusted"
            } else if seen.error.is_some() {
                "invalid"
            } else if seen.missing {
                "missing"
            } else {
                "trusted"
            };
            let mut agents = Vec::new();
            let mut pending = Vec::new();
            // In a shared sandbox project, an approved item changed since
            // it was approved waits for the owner too, its last version on.
            let versions = match (self.shared(folder), seen.text.as_deref()) {
                (true, Some(text)) => file::versions_in(text),
                _ => BTreeMap::new(),
            };
            let changed = |item: &str| {
                versions.get(item).is_some_and(|now| {
                    trust
                        .version(folder, item)
                        .is_some_and(|approved| approved != now)
                })
            };
            // The file as hashed, when it checks; else what its bindings
            // recorded, which runs on while it does not.
            let fresh = seen
                .checked
                .as_ref()
                .filter(|_| seen.error.is_none() && seen.text.is_some());
            // A workflow's, as applied.
            let from_workflows = seen
                .applied
                .iter()
                .flat_map(|applied| &applied.agents)
                .filter(|agent| file::from_workflow(&agent.id))
                .cloned();
            let declared: Vec<file::Agent> = match fresh {
                Some(checked) => checked
                    .agents
                    .iter()
                    .cloned()
                    .chain(from_workflows)
                    .collect(),
                None => store
                    .agents
                    .iter()
                    .filter(|agent| agent.folder == *folder && !agent.superseded)
                    .filter_map(|agent| file::recorded(agent).map(|(agent, _)| agent))
                    .collect(),
            };
            for declared in &declared {
                let id = &declared.id;
                let binding = store
                    .agents
                    .iter()
                    .find(|agent| agent.folder == *folder && agent.id == *id && !agent.superseded);
                let run = self.runs.get(&(folder.clone(), id.clone()));
                let running = binding.is_some_and(|binding| {
                    live.iter().any(|agent| {
                        ["conversation_key", "process_key"].iter().any(|field| {
                            agent[*field]
                                .as_str()
                                .is_some_and(|value| binding.names(value))
                        })
                    })
                });
                let approved = trust.approves(folder, "agent", id);
                let (state, reason) = match binding {
                    _ if !trusted => ("untrusted", None),
                    _ if !approved && fresh.is_some() => (
                        "awaiting_approval",
                        Some("added to the file since you trusted it: approve it from the chooser or the app".into()),
                    ),
                    Some(binding) if binding.failed.is_some() => (
                        "failed",
                        binding.failed.as_ref().map(bindings::Failure::shown),
                    ),
                    Some(binding) if binding.paused => ("paused", None),
                    Some(binding) if binding.starting.is_some() => ("starting", None),
                    Some(binding) if binding.idle_stopped && !running => (
                        "idle_stopped",
                        Some("stopped while idle; a prompt, schedule, or team update starts it".into()),
                    ),
                    Some(_) if running => ("running", run.and_then(|run| run.note.clone())),
                    Some(binding)
                        if binding.place.is_none()
                            && let Some(why) =
                                denied_everywhere(folder, declared.provider.as_str()) =>
                    {
                        ("waiting_place", Some(why))
                    }
                    Some(binding) if binding.place.is_none() && declared.on.is_some() => (
                        "waiting_place",
                        declared.on.as_ref().map(|on| {
                            format!("no place matches on = {{ {} }}; it starts once one does", on.describe())
                        }),
                    ),
                    _ => ("waiting", run.and_then(|run| run.note.clone())),
                };
                let mut status = agent_status(
                    declared,
                    state,
                    reason,
                    binding.and_then(|binding| binding.conversation_key.clone()),
                );
                status.place = binding
                    .and_then(|binding| binding.place.as_ref())
                    .map(|placed| placed.place.clone());
                if trusted && fresh.is_some() && (!approved || changed(&file::item("agent", id))) {
                    pending.push(file::Pending::agent(status.clone()));
                }
                agents.push(status);
            }
            let runs = |agent: &Declared| {
                live.iter().any(|listed| {
                    ["conversation_key", "process_key"].iter().any(|field| {
                        listed[*field]
                            .as_str()
                            .is_some_and(|value| agent.names(value))
                    })
                })
            };
            for old in store
                .agents
                .iter()
                .filter(|agent| agent.folder == *folder && agent.superseded && runs(agent))
            {
                let Some((recorded, _)) = file::recorded(old) else {
                    continue;
                };
                agents.push(agent_status(
                    &recorded,
                    "superseded",
                    Some("no longer managed: its file changed or dropped it".into()),
                    old.conversation_key.clone(),
                ));
            }
            let branch = self
                .default_ref(folder)
                .map(|at| match at.remote {
                    Some(remote) => format!("{remote}/{}", at.branch),
                    None => at.branch,
                })
                .unwrap_or_default();
            files.push(FileStatus {
                folder: folder.clone(),
                id: file::project_key(folder).unwrap_or_default(),
                branch,
                project: file::project_key(folder)
                    .and_then(|id| crate::projects::registry::name_of(&id))
                    .unwrap_or_else(|| seen.project.clone()),
                checked_as: seen.project.clone(),
                state,
                trusted,
                error: seen.error.clone(),
                note: note(
                    [
                        seen.checked
                            .as_ref()
                            .and_then(|checked| checked.note.clone()),
                        seen.workflow_note.clone(),
                    ]
                    .into_iter()
                    .flatten()
                    .reduce(|a, b| format!("{a}; {b}")),
                    fresh,
                ),
                pending: {
                    if trusted && let Some(checked) = fresh {
                        pending.extend(checked.schedules.iter().filter_map(|schedule| {
                            let shown = schedule_status(schedule)?;
                            (!trust.approves(folder, "schedule", &shown.id)
                                || changed(&file::item("schedule", &shown.id)))
                            .then(|| file::Pending::schedule(shown))
                        }));
                        pending.extend(
                            checked
                                .workflows
                                .iter()
                                .filter(|name| !trust.approves(folder, "workflow", name))
                                .map(|name| file::Pending::workflow(name.clone())),
                        );
                    }
                    pending
                },
                hash: file::content_hash(seen.text.as_deref()),
                workflows: fresh
                    .or(seen.applied.as_ref())
                    .map(|checked| checked.workflows.clone())
                    .unwrap_or_default(),
                // The file's as hashed, else those in effect; a workflow's in effect.
                schedules: match fresh {
                    Some(checked) => checked
                        .schedules
                        .iter()
                        .chain(seen.synced.iter().flatten().filter(|schedule| {
                            schedule
                                .source
                                .as_ref()
                                .is_some_and(|source| file::from_workflow(&source.id))
                        }))
                        .filter_map(schedule_status)
                        .collect(),
                    None => seen
                        .synced
                        .iter()
                        .flatten()
                        .filter_map(schedule_status)
                        .collect(),
                },
                agents,
            });
        }
        file::publish(files);
    }
}

/// What the owner should know of how a file reads: its own note, then the
/// workflows it names that the owner's config does not have.
fn note(own: Option<String>, checked: Option<&Checked>) -> Option<String> {
    let unknown: Vec<&str> = checked
        .into_iter()
        .flat_map(|checked| &checked.workflows)
        .filter(|name| !crate::workflows::resolve::known(name))
        .map(String::as_str)
        .collect();
    let unknown = (!unknown.is_empty()).then(|| {
        format!(
            "workflows: none installed named {}; install it or take it out",
            unknown.join(", ")
        )
    });
    match (own, unknown) {
        (Some(own), Some(unknown)) => Some(format!("{own}; {unknown}")),
        (own, unknown) => own.or(unknown),
    }
}

struct Started {
    process_key: String,
    conversation_key: String,
    session_id: Option<String>,
    note: Option<String>,
}

enum Failed {
    /// Nothing started.
    Certain(anyhow::Error),
    /// Something may have: never started again on its own.
    Uncertain(anyhow::Error),
    /// Its conversation is gone from its sandbox: only the owner starts a
    /// fresh one.
    Gone(anyhow::Error),
}

/// A sandbox's answer as a start's outcome: refused is certain; an ended
/// link may have started it.
fn sandbox_failure(error: anyhow::Error) -> Failed {
    if vendetta_protocol::uncertain(&error) {
        Failed::Uncertain(error)
    } else {
        Failed::Certain(error)
    }
}

/// What became of a brief sent: nothing to note when it was taken.
fn brief_note(sent: Result<Value>) -> Option<String> {
    match sent {
        Ok(sent) if sent["submitted"] == true || sent["prompt"].is_string() => None,
        Ok(sent) => Some(format!(
            "its brief was not taken: {}",
            sent["reason"].as_str().unwrap_or("refused")
        )),
        Err(error) => Some(format!("its brief may not have been sent: {error:#}")),
    }
}

/// A launched agent that never showed. A fresh start's outcome stays
/// unknown, so it is never repeated. A resume goes back on the backoff: its
/// next try runs through the resume journal, which refuses while anything
/// runs that conversation or the last launch's pane root has not exited, so
/// a conversation never runs twice.
fn never_showed(resume: bool, error: anyhow::Error) -> Failed {
    if resume {
        Failed::Certain(error.context("the resumed agent never showed; trying again once the resume journal shows nothing runs it"))
    } else {
        Failed::Uncertain(error)
    }
}

struct Found {
    id: String,
    process_key: String,
    conversation_key: String,
    session_id: Option<String>,
}

impl Found {
    fn started(self, note: Option<String>) -> Started {
        Started {
            process_key: self.process_key,
            conversation_key: self.conversation_key,
            session_id: self.session_id,
            note,
        }
    }
}

/// What `create_agent` takes to start `spec` in `project`.
fn create_args(
    spec: &file::Agent,
    project: &str,
    choice: &vendetta_agents::agents::harnesses::Choice,
) -> Value {
    let mut args = json!({"provider": spec.provider, "cwd": spec.cwd, "project": project});
    // A harness that names at launch takes it there; the names store names the rest.
    if let Some(name) = spec.name.as_ref().filter(|_| {
        vendetta_agents::agents::harness::capabilities(spec.provider.as_str()).names_at_launch
    }) {
        args["name"] = json!(name);
    }
    if let Some(model) = &choice.model {
        args["model"] = json!(model);
    }
    if let Some(effort) = &choice.effort {
        args["effort"] = json!(effort);
    }
    // Its workflow's named role, which adds that role's text to its own.
    if let Some(role) = &spec.role {
        args["role"] = json!(role);
    }
    if spec.manager {
        args["manager"] = json!(true);
        if let Some(brief) = &spec.brief {
            args["task"] = json!(brief);
        }
    }
    args
}

fn listed(control: &mut dyn Handle) -> Vec<Value> {
    control
        .call("list_agents", json!({}))
        .ok()
        .and_then(|mut listing| listing["agents"].take().as_array().cloned())
        .unwrap_or_default()
}

/// The agent a launch started, by its pane; with `ready`, once it names its
/// conversation and takes input. At most [`STARTUP`], beating `heartbeat`
/// each round, and no longer once the process it saw has exited.
fn await_agent(
    control: &mut dyn Handle,
    receipt: &Value,
    provider: &str,
    ready: bool,
    claim: &(String, String, i64),
    heartbeat: &vendetta_protocol::Heartbeat,
) -> Result<Found> {
    let pane = receipt["pane"].as_str().unwrap_or_default().to_owned();
    let server = receipt["server_key"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    anyhow::ensure!(!pane.is_empty(), "The launch named no pane");
    await_listed(
        control,
        &|agent| {
            agent["pane"] == pane.as_str()
                && agent["server_key"] == server.as_str()
                && agent["provider"] == provider
        },
        ready,
        true,
        vendetta_protocol::deadline("PROJECT_STARTUP", STARTUP),
        claim,
        heartbeat,
    )
}

/// The listed agent `matches` picks: as [`await_agent`]. `here` says its
/// process is on this host, so one seen and gone has exited; a sandbox's
/// is only known by its listing.
fn await_listed(
    control: &mut dyn Handle,
    matches: &dyn Fn(&Value) -> bool,
    ready: bool,
    here: bool,
    within: Duration,
    claim: &(String, String, i64),
    heartbeat: &vendetta_protocol::Heartbeat,
) -> Result<Found> {
    let mut seen: Option<String> = None;
    let deadline = Instant::now() + within;
    loop {
        heartbeat.beat();
        // The owner stopped it meanwhile, perhaps before it ever showed.
        anyhow::ensure!(
            !stopped_while_starting(claim),
            "The owner stopped it while it started"
        );
        let agent = listed(control).into_iter().find(|agent| matches(agent));
        if here && agent.is_none() && seen.as_deref().is_some_and(|key| !process_alive(Some(key))) {
            anyhow::bail!(
                "The started agent exited before it {}",
                if ready { "took input" } else { "settled" }
            );
        }
        if let Some(agent) = agent {
            let session = agent["session_id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_owned);
            let found = Found {
                id: agent["id"].as_str().unwrap_or_default().to_owned(),
                process_key: agent["process_key"].as_str().unwrap_or_default().to_owned(),
                conversation_key: agent["conversation_key"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                session_id: session.clone(),
            };
            let taking = !ready
                || (session.is_some()
                    && control
                        .call(
                            "read_agent",
                            json!({"id": found.id, "lines": 1, "check_input": true}),
                        )
                        .is_ok_and(|status| status["input_ready"] == true));
            if !found.process_key.is_empty() {
                seen = Some(found.process_key.clone());
            }
            if !found.process_key.is_empty() && taking {
                return Ok(found);
            }
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "The started agent did not {} in time",
            if ready { "take input" } else { "appear" }
        );
        thread::sleep(Duration::from_millis(250));
    }
}

/// The one seam to teams: puts `member` in `manager`'s team and mutes it, as
/// an agent a manager starts; a sub-manager joins as any member does.
pub(super) fn place_in_team(control: &mut dyn Handle, manager: &str, member: &str) -> Result<()> {
    use vendetta_protocol::rpc::teams::{AssignAgents, MuteAgents};
    let assigned = vendetta_agents::agents::handle::request(
        control,
        &AssignAgents {
            manager: Some(manager.to_owned()),
            members: vec![member.to_owned()],
        },
    )?;
    if !assigned.members.is_empty() {
        vendetta_agents::agents::handle::request(
            control,
            &MuteAgents {
                agents: vec![member.to_owned()],
                muted: true,
            },
        )?;
    }
    Ok(())
}

/// The sandbox's own keys of what a folder's file declares in sandbox `name`.
fn declared_in(store: &bindings::Store, folder: &str, name: &str) -> Vec<String> {
    let mut keys: Vec<String> = store
        .agents
        .iter()
        .filter(|agent| agent.active() && agent.folder == folder)
        .flat_map(|agent| {
            [
                agent.conversation_key.as_deref(),
                agent.process_key.as_deref(),
            ]
        })
        .flatten()
        .filter_map(vendetta_protocol::sandbox_identity)
        .filter(|(sandbox, _)| *sandbox == name)
        .map(|(_, inner)| inner.to_owned())
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

/// What a declared agent runs with: its file's choice, else a member's
/// manager's team choices, else the workflows' `[team]`.
fn choice_for(
    spec: &file::Agent,
    store: &bindings::Store,
    folder: &str,
    project: &str,
) -> vendetta_agents::agents::harnesses::Choice {
    let chosen = vendetta_agents::agents::harnesses::Choice {
        model: spec.model.clone(),
        effort: spec.effort.clone(),
    };
    if spec.managed_by.is_none() {
        return chosen;
    }
    let teams = vendetta_agents::agents::teams::current();
    let manager_key = manager_key(spec, store, folder);
    vendetta_agents::agents::harnesses::team_choice(
        &spec.provider,
        chosen,
        manager_key
            .as_deref()
            .and_then(|key| teams.choice(key, spec.provider.as_str())),
        Some(project),
    )
}

/// The part of a checked file the owner approved.
fn approved_only(mut checked: Checked, trust: &file::Trust) -> Checked {
    let folder = checked.folder.clone();
    checked
        .agents
        .retain(|agent| trust.approves(&folder, "agent", &agent.id));
    checked.schedules.retain(|schedule| {
        schedule
            .source
            .as_ref()
            .is_some_and(|source| trust.approves(&folder, "schedule", &source.id))
    });
    checked
        .workflows
        .retain(|name| trust.approves(&folder, "workflow", name));
    checked
}

/// The key of a declared agent's declared manager, once it has one.
fn manager_key(spec: &file::Agent, store: &bindings::Store, folder: &str) -> Option<String> {
    let manager = spec.managed_by.as_ref()?;
    store
        .agents
        .iter()
        .find(|agent| agent.folder == folder && agent.id == *manager && agent.active())
        .and_then(|agent| agent.key().map(str::to_owned))
}

/// Sets the start fence on `seen`'s binding and returns it as it is now,
/// unless it changed since: paused, failed, already starting, no longer
/// trusted or managed, or its conversation forgotten or replaced.
fn claim_start(
    store: &mut bindings::Store,
    seen: &Declared,
    now_ms: i64,
    trust: &file::Trust,
) -> Option<Declared> {
    let agent = find(store, &seen.folder, &seen.id)?;
    if !trust.approves(&agent.folder, "agent", &agent.id)
        || agent.paused
        || agent.failed.is_some()
        || agent.starting.is_some()
        || agent.idle_stopped
        || !agent.active()
        || agent.session_id != seen.session_id
        || agent.provider != seen.provider
        || agent.cwd != seen.cwd
    {
        return None;
    }
    agent.starting = Some(now_ms);
    Some(agent.clone())
}

fn find<'a>(store: &'a mut bindings::Store, folder: &str, id: &str) -> Option<&'a mut Declared> {
    store
        .agents
        .iter_mut()
        .find(|agent| agent.folder == folder && agent.id == id && !agent.superseded)
}

fn fail(declared: &Declared, reason: &str) -> Result<()> {
    let detail = if reason == "crash_loop" {
        "it exited soon after starting, five times in a row"
    } else {
        "it exited before its provider named its conversation; starting it again starts a fresh one"
    };
    fail_keys(&declared.folder, &declared.id, reason, Some(detail.into()))
}

/// The binding a start claimed, while that claim still holds: an owner who
/// deleted or restarted it since wins.
fn claimed_binding<'a>(
    store: &'a mut bindings::Store,
    folder: &str,
    id: &str,
    claimed: i64,
) -> Option<&'a mut Declared> {
    find(store, folder, id).filter(|agent| agent.starting == Some(claimed))
}

/// The claim launch set on `declared`, its claimed binding.
fn claim_of(declared: &Declared) -> (String, String, i64) {
    (
        declared.folder.clone(),
        declared.id.clone(),
        declared.starting.unwrap_or_default(),
    )
}

/// Whether the owner paused the binding `claim` is starting, or its claim
/// is gone: whatever the start does next is not wanted.
fn stopped_while_starting(claim: &(String, String, i64)) -> bool {
    bindings::store().is_ok_and(|store| stopped_in(&store, claim))
}

fn stopped_in(store: &bindings::Store, claim: &(String, String, i64)) -> bool {
    let binding = store
        .agents
        .iter()
        .find(|agent| agent.folder == claim.0 && agent.id == claim.1 && !agent.superseded);
    binding.is_none_or(|agent| agent.paused || agent.starting != Some(claim.2))
}

/// Records a started agent's keys while its claim holds; `done` ends the
/// claim.
fn record_found(
    claim: &(String, String, i64),
    process_key: &str,
    conversation_key: &str,
    session_id: Option<&str>,
    done: bool,
) -> Result<()> {
    bindings::update(|store| {
        if let Some(agent) = claimed_binding(store, &claim.0, &claim.1, claim.2) {
            if done {
                agent.starting = None;
            }
            if !process_key.is_empty() {
                agent.process_key = Some(process_key.to_owned());
            }
            if !conversation_key.is_empty() && conversation_key != process_key {
                agent.conversation_key = Some(conversation_key.to_owned());
            }
            if let Some(session) = session_id {
                agent.session_id = Some(session.to_owned());
            }
        }
        Ok(())
    })
}

fn fail_keys(folder: &str, id: &str, reason: &str, detail: Option<String>) -> Result<()> {
    bindings::update(|store| {
        if let Some(agent) = find(store, folder, id) {
            agent.starting = None;
            agent.failed = Some(bindings::Failure::new(reason, detail.clone()));
        }
        Ok(())
    })
}

/// A start recorded by a worker that ended before it settled: never repeated.
fn settle_uncertain_starts() -> Result<()> {
    bindings::update(|store| {
        for agent in &mut store.agents {
            if agent.starting.take().is_some() && agent.failed.is_none() {
                agent.failed = Some(bindings::Failure::new(
                    "start_uncertain",
                    Some("the worker stopped while starting it; check, then start it again".into()),
                ));
            }
        }
        Ok(())
    })
}

/// Whether the process a key names still runs, this boot.
fn process_alive(key: Option<&str>) -> bool {
    key.and_then(vendetta_protocol::process_identity)
        .is_some_and(|(boot, _, pid, start)| {
            boot == vendetta_ui_common::process::boot_id()
                && vendetta_agents::agents::discovery::process_start(pid) == start
        })
}

/// A listed declared agent's keys, as discovery names them now.
fn record_live(declared: &Declared, agent: &Value) -> Result<()> {
    let process = agent["process_key"].as_str().filter(|key| !key.is_empty());
    let conversation = agent["conversation_key"]
        .as_str()
        .filter(|key| process.is_none_or(|process| process != *key));
    let session = agent["session_id"].as_str().filter(|id| !id.is_empty());
    if declared.process_key.as_deref() == process
        && (conversation.is_none() || declared.conversation_key.as_deref() == conversation)
        && (session.is_none() || declared.session_id.as_deref() == session)
        && declared.starting.is_none()
    {
        return Ok(());
    }
    bindings::update(|store| {
        record_seen(store, declared, process, conversation, session);
        Ok(())
    })
}

/// Records the keys a listing showed on `seen`'s binding, only while it is
/// as the pass saw it: the owner may have closed it, deleted its
/// conversation, or restarted it since the listing, and the next pass
/// decides from what is then.
fn record_seen(
    store: &mut bindings::Store,
    seen: &Declared,
    process: Option<&str>,
    conversation: Option<&str>,
    session: Option<&str>,
) -> bool {
    let Some(found) = find(store, &seen.folder, &seen.id).filter(|found| **found == *seen) else {
        return false;
    };
    found.starting = None;
    if let Some(process) = process {
        found.process_key = Some(process.to_owned());
    }
    if let Some(conversation) = conversation {
        found.conversation_key = Some(conversation.to_owned());
    }
    if let Some(session) = session {
        found.session_id = Some(session.to_owned());
    }
    true
}

/// Bindings for one folder's checked file: new agents get one, changed
/// spec is recorded, a changed provider or folder supersedes the old one,
/// agents the file dropped are superseded, and an id back in the file takes
/// back its conversation. `None` is an untrusted folder, or a trusted one
/// whose file and bindings are both gone: its agents run on, unmanaged.
/// The places a project's agents can run on: this host, with a checkout
/// of it here, and the sandbox whose clone is it, a project of its own.
fn places_for(folder: &str) -> crate::projects::placement::Places {
    use crate::projects::placement::{Candidate, Places};
    use vendetta_protocol::rpc::projects::{CheckoutState, HOST};
    let Some(key) = file::project_key(folder) else {
        return Places::default();
    };
    let records = crate::projects::registry::records().unwrap_or_default();
    let record = records.iter().find(|record| record.id == key);
    let mut candidates = Vec::new();
    let host = record
        .into_iter()
        .flat_map(|record| record.checkouts.iter())
        .filter(|checkout| checkout.own_host() && checkout.state == CheckoutState::Present)
        .find_map(|checkout| file::root_of(Path::new(&checkout.path)))
        .and_then(|root| root.to_str().map(str::to_owned))
        // The file's own root, a checkout here, is one before any record says so.
        .or_else(|| {
            (vendetta_people::people::sandboxes::project_file::sandbox_of(folder).is_none())
                .then(|| folder.to_owned())
        });
    if let Some(root) = host {
        candidates.push(Candidate {
            place: HOST.into(),
            root,
            os: std::env::consts::OS.into(),
            tags: vendetta_base::config::load_current()
                .map(|config| config.worker.tags)
                .unwrap_or_default(),
            alias: own_alias(HOST),
        });
    }
    for sandbox in vendetta_people::people::sandboxes::project_file::places() {
        if file::project_key(&sandbox.clone).as_deref() == Some(key.as_str()) {
            candidates.push(Candidate {
                alias: own_alias(&sandbox.name),
                place: sandbox.name,
                root: sandbox.clone,
                os: sandbox.os,
                tags: sandbox.tags,
            });
        }
    }
    // With a coordinator, each other worker's checkout of it: on `WORKER`
    // or `WORKER/SANDBOX`, its main checkout there when it has several.
    let fleet = crate::projects::registry::fleet_places();
    let mut theirs: Vec<&vendetta_protocol::rpc::projects::Checkout> = record
        .into_iter()
        .flat_map(|record| record.checkouts.iter())
        .filter(|checkout| !checkout.worker.is_empty() && checkout.state == CheckoutState::Present)
        .collect();
    theirs.sort_by_key(|checkout| checkout.path.len());
    let local = candidates.len();
    for checkout in theirs {
        if candidates.iter().any(|c| c.place == checkout.place) {
            continue;
        }
        let known = fleet.iter().find(|place| place.place == checkout.place);
        candidates.push(Candidate {
            place: checkout.place.clone(),
            root: checkout.path.clone(),
            os: known.map(|place| place.os.clone()).unwrap_or_default(),
            tags: known.map(|place| place.tags.clone()).unwrap_or_default(),
            alias: None,
        });
    }
    // A sandbox project's agents run in its sandbox unless its record says otherwise.
    let default = record
        .map(|record| record.default_place.clone())
        .filter(|place| place != HOST || candidates[..local].iter().all(|c| c.place == HOST))
        .or_else(|| {
            vendetta_people::people::sandboxes::project_file::sandbox_of(folder)
                .map(|link| link.sandbox.name.clone())
        })
        .unwrap_or_else(|| HOST.into());
    Places {
        candidates,
        default,
    }
}

/// `places` without those where placement rules deny `provider`.
fn allowed_places(
    places: &crate::projects::placement::Places,
    provider: &str,
) -> crate::projects::placement::Places {
    crate::projects::placement::Places {
        candidates: places
            .candidates
            .iter()
            .filter(|candidate| crate::rules::harness_denied(&candidate.place, provider).is_none())
            .cloned()
            .collect(),
        default: places.default.clone(),
    }
}

/// Why `provider` waits for a place in `folder`'s project: placement rules
/// deny it on every place it has, saying the first one's reason.
fn denied_everywhere(folder: &str, provider: &str) -> Option<String> {
    let places = places_for(folder);
    let mut reasons = places
        .candidates
        .iter()
        .map(|candidate| crate::rules::harness_denied(&candidate.place, provider));
    let first = reasons.next()??;
    reasons
        .all(|reason| reason.is_some())
        .then(|| format!("placement rules deny {provider} on every place: {first}"))
}

/// A binding as the coordinator keeps it: no folder, its keys wrapped as
/// their worker's, its place by worker name (`me` for this worker's own).
fn shared_binding(
    declared: &Declared,
    me_id: &str,
    me: &str,
    fleet: &HashSet<String>,
) -> Option<Value> {
    let mut agent = declared.clone();
    agent.folder = String::new();
    for key in [&mut agent.process_key, &mut agent.conversation_key]
        .into_iter()
        .flatten()
    {
        if vendetta_protocol::worker_identity(key).is_none()
            && let Some(wrapped) = vendetta_protocol::worker_key(me_id, key)
        {
            *key = wrapped;
        }
    }
    if let Some(placed) = &mut agent.place {
        use crate::places::{Place, join, parse, worker_names};
        let workers = worker_names(fleet.iter().map(String::as_str));
        placed.place = match parse(&placed.place, |name| workers.contains(name)) {
            Place::Worker { .. } => placed.place.clone(),
            Place::Own(own) => join(me, own),
        };
    }
    serde_json::to_value(agent).ok()
}

/// A binding the coordinator keeps, as this worker runs it in `folder`:
/// its own keys unwrapped, its own places `host` and its sandboxes'.
fn taken_binding(agent: Value, folder: &str, me_id: &str, me: &str) -> Option<Declared> {
    let mut agent: Declared = serde_json::from_value(agent).ok()?;
    agent.folder = folder.to_owned();
    for key in [&mut agent.process_key, &mut agent.conversation_key]
        .into_iter()
        .flatten()
    {
        if let Some((owner, inner)) = vendetta_protocol::worker_identity(key)
            && owner == me_id
        {
            *key = inner.to_owned();
        }
    }
    if let Some(placed) = &mut agent.place
        && let crate::places::Place::Worker { place, .. } =
            crate::places::parse(&placed.place, |name| name == me)
    {
        placed.place = place.to_owned();
    }
    Some(agent)
}

/// With a coordinator, this worker's own place `place` as the others name
/// it: its name, or `NAME/SANDBOX`. None alone, or before it was told its name.
fn own_alias(place: &str) -> Option<String> {
    if !vendetta_base::enrollment::enrolled() {
        return None;
    }
    let me = crate::projects::registry::me();
    (!me.is_empty()).then(|| crate::places::join(&me, place))
}

/// An agent's `cwd` in the file, resolved in its file's root, as it is in
/// checkout `root`.
fn cwd_in(folder: &str, cwd: &str, root: &str) -> String {
    match Path::new(cwd).strip_prefix(folder) {
        Ok(rest) if rest.as_os_str().is_empty() => root.to_owned(),
        Ok(rest) => Path::new(root).join(rest).to_string_lossy().into_owned(),
        Err(_) => cwd.to_owned(),
    }
}

fn bind(
    folder: &str,
    checked: Option<&Checked>,
    trusted: bool,
    places: &crate::projects::placement::Places,
) -> Result<()> {
    use crate::projects::placement::{decide, random};
    use vendetta_agents::agents::bindings::Placed;
    bindings::update(|store| {
        let Some(checked) = checked else {
            for agent in store
                .agents
                .iter_mut()
                .filter(|agent| agent.folder == folder)
            {
                if trusted {
                    // The file is gone: no longer managed.
                    if !agent.superseded {
                        agent.superseded = true;
                    }
                } else {
                    agent.untrusted = true;
                }
            }
            store
                .agents
                .retain(|agent| !(agent.superseded && agent.key().is_none()));
            return Ok(());
        };
        for agent in store
            .agents
            .iter_mut()
            .filter(|agent| agent.folder == folder)
        {
            agent.untrusted = false;
        }
        for agent in &checked.agents {
            let existing = store
                .agents
                .iter_mut()
                .find(|bound| bound.folder == folder && bound.id == agent.id && !bound.superseded);
            // Where it runs: as it was placed, or, bound before agents were
            // placed, in its file's root.
            let current = existing.as_ref().and_then(|bound| {
                bound.place.clone().or_else(|| {
                    places
                        .candidates
                        .iter()
                        .find(|c| c.root == folder)
                        .map(|c| Placed {
                            place: c.place.clone(),
                            root: c.root.clone(),
                            selector: String::new(),
                        })
                })
            });
            // Places where placement rules deny its harness drop out.
            let allowed = allowed_places(places, agent.provider.as_str());
            let placed = decide(current.as_ref(), agent.on.as_ref(), &allowed, random);
            let cwd = placed
                .as_ref()
                .map(|placed| cwd_in(folder, &agent.cwd, &placed.root));
            if let Some(bound) = existing {
                let same_place = match (&placed, &bound.place) {
                    (Some(placed), Some(was)) => {
                        placed.place == was.place && placed.root == was.root
                    }
                    (Some(placed), None) => placed.root == folder,
                    (None, None) => bound.session_id.is_none(),
                    (None, Some(_)) => false,
                };
                if bound.provider == agent.provider.as_str()
                    && same_place
                    && cwd.as_ref().is_none_or(|cwd| *cwd == bound.cwd)
                {
                    let spec = agent.spec(&checked.project);
                    if bound.spec != spec {
                        bound.spec = spec;
                    }
                    if bound.place != placed {
                        bound.place = placed;
                    }
                    continue;
                }
                // Another provider, folder, or place: the old conversation
                // runs on, unmanaged.
                bound.superseded = true;
            }
            let cwd = cwd.unwrap_or_else(|| agent.cwd.clone());
            // An id back in the file takes back its conversation, the newest
            // left with its provider, folder, and place.
            if let Some(bound) = store.agents.iter_mut().rev().find(|bound| {
                bound.folder == folder
                    && bound.id == agent.id
                    && bound.superseded
                    && bound.provider == agent.provider.as_str()
                    && bound.cwd == cwd
                    && placed.is_some()
                    && bound.place.as_ref().map(|p| &p.root) == placed.as_ref().map(|p| &p.root)
            }) {
                bound.superseded = false;
                bound.spec = agent.spec(&checked.project);
                bound.place = placed;
                continue;
            }
            // The store is bounded: the oldest superseded binding goes first.
            if store.agents.len() >= bindings::MAX_DECLARED
                && let Some(oldest) = store.agents.iter().position(|bound| bound.superseded)
            {
                store.agents.remove(oldest);
            }
            store.agents.push(Declared {
                folder: folder.to_owned(),
                id: agent.id.clone(),
                provider: agent.provider.as_str().to_owned(),
                cwd,
                process_key: None,
                conversation_key: None,
                session_id: None,
                paused: false,
                idle_stopped: false,
                failed: None,
                superseded: false,
                untrusted: false,
                starting: None,
                // None while no place matches its `on`: it waits for one.
                place: placed,
                spec: agent.spec(&checked.project),
            });
        }
        let ids: HashSet<&str> = checked
            .agents
            .iter()
            .map(|agent| agent.id.as_str())
            .collect();
        for bound in store
            .agents
            .iter_mut()
            .filter(|bound| bound.folder == folder)
        {
            if !ids.contains(bound.id.as_str()) {
                bound.superseded = true;
            }
        }
        // A superseded binding that never named a process has nothing to show.
        store
            .agents
            .retain(|agent| !(agent.superseded && agent.key().is_none()));
        Ok(())
    })
    .context("Declared agents")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failing_fetch_is_said_once_until_it_changes_or_clears() {
        let mut failing = HashMap::new();
        let repo = Path::new("/r/shop");
        let login = || Some("Fetching origin/main: fatal: unable to get password".to_owned());
        assert_eq!(
            fetch_change(&mut failing, repo, login()).as_deref(),
            Some("Project files: /r/shop: Fetching origin/main: fatal: unable to get password")
        );
        assert_eq!(fetch_change(&mut failing, repo, login()), None);
        // Another project fails on its own account.
        assert!(fetch_change(&mut failing, Path::new("/r/blog"), login()).is_some());
        assert!(fetch_change(&mut failing, repo, Some("timed out".into())).is_some());
        assert_eq!(
            fetch_change(&mut failing, repo, None).as_deref(),
            Some("Project files: /r/shop: fetched again")
        );
        assert_eq!(fetch_change(&mut failing, repo, None), None);
        assert!(fetch_change(&mut failing, repo, login()).is_some());
    }

    #[test]
    fn a_cwd_in_the_file_is_the_same_folder_in_another_checkout() {
        assert_eq!(cwd_in("/r/shop", "/r/shop", "/m/shop"), "/m/shop");
        assert_eq!(
            cwd_in("/r/shop", "/r/shop/backend", "/m/shop"),
            "/m/shop/backend"
        );
        assert_eq!(cwd_in("/r/shop", "/elsewhere", "/m/shop"), "/elsewhere");
    }

    fn bound(folder: &str, session: Option<&str>) -> Declared {
        Declared {
            folder: folder.into(),
            id: "a".into(),
            provider: "fixture".into(),
            cwd: folder.into(),
            process_key: None,
            conversation_key: None,
            session_id: session.map(str::to_owned),
            paused: false,
            idle_stopped: false,
            failed: None,
            superseded: false,
            untrusted: false,
            starting: None,
            place: None,
            spec: bindings::Spec::default(),
        }
    }

    #[test]
    fn a_start_is_claimed_only_while_the_binding_is_as_seen() {
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let folder = dir.path().to_str().unwrap().to_owned();
        let status = vendetta_instance::command("git")
            .args(["init", "-q", &folder])
            .output()
            .unwrap();
        assert!(status.status.success());
        let key = file::project_key(&folder).unwrap();
        let trusted = |approved: &[&str]| file::Trust {
            projects: BTreeMap::from([(
                key.clone(),
                file::Trusted {
                    trusted_ms: 1,
                    approved: approved.iter().map(|item| (*item).to_owned()).collect(),
                    versions: Default::default(),
                },
            )]),
        };
        let trust = trusted(&["agent:a"]);
        let seen = bound(&folder, Some("s1"));
        let mut store = bindings::Store {
            agents: vec![seen.clone()],
        };
        // Untrusted or unapproved now, though the pass saw it otherwise.
        assert!(claim_start(&mut store, &seen, 6, &file::Trust::default()).is_none());
        assert!(claim_start(&mut store, &seen, 6, &trusted(&[])).is_none());
        let claimed = claim_start(&mut store, &seen, 7, &trust).unwrap();
        assert_eq!(claimed.starting, Some(7));
        assert!(
            claim_start(&mut store, &seen, 8, &trust).is_none(),
            "already starting"
        );
        // A claim the owner replaced writes nothing back.
        store.agents[0].starting = Some(99);
        assert!(claimed_binding(&mut store, &folder, "a", 7).is_none());
        assert!(claimed_binding(&mut store, &folder, "a", 99).is_some());
        for change in [
            |agent: &mut Declared| agent.paused = true,
            |agent: &mut Declared| agent.session_id = None,
            |agent: &mut Declared| agent.failed = Some(bindings::Failure::new("crash_loop", None)),
            |agent: &mut Declared| agent.untrusted = true,
        ] {
            let mut agent = seen.clone();
            change(&mut agent);
            let mut store = bindings::Store {
                agents: vec![agent],
            };
            assert!(claim_start(&mut store, &seen, 9, &trust).is_none());
            assert!(store.agents[0].starting.is_none());
        }
    }

    #[test]
    fn a_listed_agent_is_recorded_only_while_its_binding_is_as_seen() {
        let seen = bound("/r/shop", Some("s1"));
        let mut store = bindings::Store {
            agents: vec![seen.clone()],
        };
        assert!(record_seen(
            &mut store,
            &seen,
            Some("p1"),
            Some("c1"),
            Some("s1")
        ));
        assert_eq!(store.agents[0].conversation_key.as_deref(), Some("c1"));
        assert_eq!(store.agents[0].process_key.as_deref(), Some("p1"));
        // Deleted, closed, or started again since the listing: as it is now.
        let listed = store.agents[0].clone();
        for change in [
            |agent: &mut Declared| {
                agent.paused = true;
                agent.conversation_key = None;
                agent.process_key = None;
                agent.session_id = None;
            },
            |agent: &mut Declared| agent.paused = true,
            |agent: &mut Declared| agent.starting = Some(9),
        ] {
            let mut agent = listed.clone();
            change(&mut agent);
            let now = agent.clone();
            let mut store = bindings::Store {
                agents: vec![agent],
            };
            assert!(!record_seen(
                &mut store,
                &listed,
                Some("p2"),
                Some("c2"),
                Some("s2")
            ));
            assert_eq!(store.agents[0], now);
        }
    }

    #[test]
    fn a_start_is_given_up_once_the_owner_pauses_it_or_its_claim_ends() {
        let mut claimed = bound("/r/shop", Some("s1"));
        claimed.starting = Some(9);
        let claim = claim_of(&claimed);
        let store = |agent: &Declared| bindings::Store {
            agents: vec![agent.clone()],
        };
        assert!(!stopped_in(&store(&claimed), &claim));
        for change in [
            |agent: &mut Declared| agent.paused = true,
            |agent: &mut Declared| agent.starting = None,
            |agent: &mut Declared| agent.starting = Some(10),
            |agent: &mut Declared| agent.superseded = true,
        ] {
            let mut agent = claimed.clone();
            change(&mut agent);
            assert!(stopped_in(&store(&agent), &claim), "{agent:?}");
        }
    }

    #[test]
    fn a_resume_that_never_showed_is_retried_but_a_fresh_start_never_is() {
        assert!(matches!(
            never_showed(true, anyhow::anyhow!("late")),
            Failed::Certain(_)
        ));
        assert!(matches!(
            never_showed(false, anyhow::anyhow!("late")),
            Failed::Uncertain(_)
        ));
    }

    #[test]
    fn a_pass_that_started_an_agent_is_followed_at_once() {
        assert_eq!(next_pass(true), None);
        assert_eq!(next_pass(false), Some(PASS));
    }

    #[test]
    fn a_binding_moves_between_workers_as_each_names_it() {
        let inner = vendetta_protocol::conversation_key("boot", "omp", 7, "11", "session");
        let (a, b) = ("00112233aabbccdd", "ffeeddccbbaa9988");
        let mut on_b = bound("/a/shop", None);
        on_b.conversation_key = vendetta_protocol::worker_key(b, &inner);
        on_b.place = Some(vendetta_agents::agents::bindings::Placed {
            place: "b".into(),
            root: "/b/shop".into(),
            selector: "sandbox = \"b\"".into(),
        });
        let fleet: HashSet<String> = ["b".to_owned()].into();
        let shared = shared_binding(&on_b, a, "a", &fleet).unwrap();
        assert_eq!(shared["folder"], "");
        assert_eq!(shared["place"]["place"], "b");
        // B takes it up as its own: its key unwrapped, on its host.
        let taken = taken_binding(shared, "/b/shop", b, "b").unwrap();
        assert_eq!(taken.folder, "/b/shop");
        assert_eq!(taken.conversation_key.as_deref(), Some(inner.as_str()));
        let placed = taken.place.clone().unwrap();
        assert_eq!(
            (placed.place.as_str(), placed.root.as_str()),
            ("host", "/b/shop")
        );
        // And sent back from B, A reads it as it was.
        let back = shared_binding(&taken, b, "b", &HashSet::new()).unwrap();
        let again = taken_binding(back, "/a/shop", a, "a").unwrap();
        assert_eq!(again.conversation_key, on_b.conversation_key);
        assert_eq!(again.place, on_b.place);
    }

    #[test]
    fn backoff_grows_and_caps() {
        assert_eq!(backoff(1), Duration::from_secs(5));
        assert_eq!(backoff(2), Duration::from_secs(30));
        assert_eq!(backoff(3), Duration::from_secs(120));
        assert_eq!(backoff(9), Duration::from_secs(600));
    }
}
