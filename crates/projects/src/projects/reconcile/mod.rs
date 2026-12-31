//! The worker's reconciler for project files: it finds `vendetta.toml` at the
//! roots of the projects it knows, keeps a trusted file's schedules in step
//! with it, and keeps its declared agents running: started the first time,
//! resumed whenever they exit, paced, and failed after a crash loop.

mod agents;
mod files;
mod fleet;
mod launch;
mod state;
#[cfg(test)]
mod tests;

use agents::listed;
use files::fetch_loop;
use state::settle_starts;

#[cfg(test)]
use {
    serde_json::json, state::claimed_binding, std::path::Path,
    vendetta_agents::agents::bindings::Declared,
};

use crate::projects::file::{self, Checked};
use crate::projects::handle::Handle;
use anyhow::Result;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, mpsc::Receiver},
    time::{Duration, Instant},
};
use vendetta_agents::agents::bindings;
use vendetta_agents::agents::handle::{Open, SharedScan};
/// Tells the owner something: a title and a line.
pub type Alerter = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// Starts watching the worker's agent listings; dropping the receiver ends it.
pub type Watcher =
    Arc<dyn Fn() -> Receiver<vendetta_agents::agents::handle::Listing> + Send + Sync>;

/// How often candidate roots are found again and untrusted files read.
pub(super) const COLD: Duration = Duration::from_secs(60);
/// Files are read again at least this often; inotify wakes a trusted
/// folder's change at once. `VENDETTA_TEST_PROJECT_READ_MS` in a test.
pub(super) const WARM: Duration = Duration::from_secs(30);
pub(super) const PASS: Duration = Duration::from_secs(1);
/// How long a pass, all its files together, waits for a scheduled run that
/// holds the schedules: far below the thread's heartbeat.
/// `VENDETTA_TEST_SCHEDULE_LOCK_MS` in a test.
pub(super) const SCHEDULE_LOCK: Duration = Duration::from_secs(3);
/// A run shorter than this is a quick exit.
pub(super) const QUICK: Duration = Duration::from_secs(5 * 60);
/// How long a start has to name a conversation.
pub(super) const NAMED_WITHIN: Duration = Duration::from_secs(120);
/// The quick exits in a row that mark an agent failed.
pub(super) const CRASH_LOOP: u32 = 5;
pub(super) const STARTS_PER_MINUTE: usize = 4;
/// How long a started agent has to appear and take its brief.
/// `VENDETTA_TEST_PROJECT_STARTUP_MS` in a test.
pub(super) const STARTUP: Duration = Duration::from_secs(30);
pub(super) const MAX_ROOTS: usize = 512;
/// A sandbox is told its declared agents again at least this often.
pub(super) const TELL_AGAIN: Duration = Duration::from_secs(30);
/// A sandbox's agent starts in its container and is listed through its link.
pub(super) const SANDBOX_STARTUP: Duration = Duration::from_secs(60);
/// How long a running sandbox may take to say whether it keeps a conversation.
pub(super) const SANDBOX_HISTORY_CALL: Duration = Duration::from_secs(10);
/// How often an agent that may stop while idle is checked.
pub(super) const IDLE_CHECK: Duration = Duration::from_secs(30);
/// How long team updates held for a woken manager wait for it to take input.
pub(super) const HELD_FOR: Duration = Duration::from_secs(5 * 60);
/// The longest prompt the held updates make together.
pub(super) const MAX_HELD_TEXT: usize = 60 * 1024;

/// Tests pace restarts a second apart, lift the start limit, check idle stops each second,
/// and look for new project roots each second after the worker starts.
pub(super) fn fast() -> bool {
    vendetta_instance::var_os("VENDETTA_TEST_FAST_RESTARTS").is_some()
}

pub(super) fn starts_per_minute() -> usize {
    if fast() { 60 } else { STARTS_PER_MINUTE }
}

pub(super) fn backoff(quick: u32) -> Duration {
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

/// Starts the reconciler on its own watched thread.
pub fn start(
    tmux_socket: PathBuf,
    watcher: Watcher,
    alert: Alerter,
    scans: Option<SharedScan>,
) -> std::io::Result<()> {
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
                vendetta_protocol_rt::Heartbeat::new("Project files", Duration::from_secs(120));
            let mut reconciler = Reconciler::new(tmux_socket, alert, scans);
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
pub(super) fn next_pass(started: bool) -> Option<Duration> {
    (!started).then(|| vendetta_protocol::scaled(PASS))
}

/// What one file was when last read.
#[derive(Default)]
pub(super) struct Seen {
    pub(super) text: Option<String>,
    /// The last file that checked, applied while a newer one does not.
    pub(super) checked: Option<Checked>,
    /// What of it applies: what the owner approved, at the version they
    /// approved in a shared sandbox project.
    pub(super) applied: Option<Checked>,
    pub(super) error: Option<String>,
    pub(super) project: String,
    /// The project the folder was known as when the file was last checked.
    pub(super) known_as: Option<String>,
    /// The schedules last synced, so an unchanged file syncs nothing.
    pub(super) synced: Option<Vec<vendetta_scheduler::Schedule>>,
    /// The file is gone or empty, as a branch switch or an editor writing in
    /// place leaves it: no change to the agents and schedules it declared,
    /// but its workflows are gone from `applied`.
    pub(super) missing: bool,
    /// Why a workflow that applies declares nothing here.
    pub(super) workflow_note: Option<String>,
}

/// One declared agent's run, in memory.
#[derive(Default)]
pub(super) struct Run {
    pub(super) started: Option<Instant>,
    pub(super) quick: u32,
    /// Tries in a row that could not ask where it ran.
    pub(super) waits: u32,
    pub(super) next: Option<Instant>,
    /// When it was first seen gone.
    pub(super) exited: Option<Instant>,
    /// The process counted as its last exit: a listing taken before that
    /// exit still shows it, and must not count it as running again.
    pub(super) ended: Option<String>,
    /// Why its team placement or brief failed, for its status.
    pub(super) note: Option<String>,
    pub(super) team_tried: Option<(String, String)>,
    pub(super) named: Option<(String, String)>,
    /// When a running sandbox's listing first lacked it: a listing can
    /// trail a start, so only a while gone counts as an exit.
    pub(super) missing_since: Option<Instant>,
    /// While it may stop idle: its activity key, unchanged since then.
    pub(super) idle: Option<(String, Instant)>,
    pub(super) idle_checked: Option<Instant>,
}

/// How long a sandbox agent must be missing from its running sandbox's
/// listing before it counts as exited.
pub(super) const SANDBOX_GONE: Duration = Duration::from_secs(5);

pub(super) struct Reconciler {
    pub(super) socket: PathBuf,
    pub(super) alert: Alerter,
    pub(super) scans: Option<SharedScan>,
    pub(super) control: Option<(
        Box<dyn Handle>,
        Arc<vendetta_agents::terminals::terminal::Terminals>,
    )>,
    /// The worker's own calls that reach sandboxes: their agents are
    /// started, resumed, and placed in teams there.
    pub(super) routed: Option<Box<dyn Handle>>,
    /// The sandboxes as this pass sees them.
    pub(super) view: vendetta_people::people::sandboxes::project_file::View,
    /// With a coordinator: the other workers' places, and their agents
    /// this pass, while one of ours is placed there.
    pub(super) fleet: HashSet<String>,
    pub(super) fleet_live: Vec<Value>,
    /// What each sandbox was last told its declared agents are, and when.
    pub(super) told: HashMap<String, (Vec<String>, Instant)>,
    /// Declared agents told to the owner as waiting for a sandbox, until placed.
    pub(super) waiting: HashSet<(String, String)>,
    pub(super) live: Option<vendetta_agents::agents::handle::Listing>,
    pub(super) roots: BTreeSet<String>,
    /// The project each root is known as, for a file that names none.
    pub(super) known_as: HashMap<String, String>,
    pub(super) roots_at: Option<Instant>,
    pub(super) read_at: Option<Instant>,
    pub(super) last_trust: Option<file::Trust>,
    pub(super) files: BTreeMap<String, Seen>,
    pub(super) runs: HashMap<(String, String), Run>,
    pub(super) starts: VecDeque<Instant>,
    pub(super) wake: vendetta_base::file_wake::Wake,
    /// Started with the worker: a recorded start whose outcome is unknown.
    pub(super) first: bool,
    /// A watched folder changed.
    pub(super) woken: bool,
    /// The last pass started an agent.
    pub(super) started: bool,
    pub(super) born: Instant,
    /// Each folder's repository's default branch, as last read with the
    /// files: each pass asks twice for every trusted root.
    pub(super) refs:
        std::cell::RefCell<HashMap<String, Option<crate::projects::branch::DefaultRef>>>,
    /// The workflows as last applied: a change applies the files again.
    pub(super) workflows_at: Vec<(String, String)>,
}

impl Reconciler {
    fn new(socket: PathBuf, alert: Alerter, scans: Option<SharedScan>) -> Self {
        Self {
            socket,
            alert,
            scans,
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

    pub(super) fn control(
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
                    scans: self.scans.clone(),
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
    pub(super) fn routed(&mut self) -> Result<&mut dyn Handle> {
        if self.routed.is_none() {
            let host = self.control()?.1;
            self.routed = Some(crate::projects::handle::open(
                host,
                Open {
                    without_peers: true,
                    scans: self.scans.clone(),
                    ..Default::default()
                },
            ));
        }
        Ok(self.routed.as_deref_mut().expect("just made"))
    }

    /// Whether a trusted folder has an agent to keep running.
    pub(super) fn declares(&self) -> bool {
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

    pub(super) fn master(&self) -> Option<String> {
        vendetta_agents::agents::master_start::project(&self.socket)
            .ok()
            .flatten()
            .map(str::to_owned)
    }

    fn pass(&mut self, heartbeat: &vendetta_protocol_rt::Heartbeat) -> Result<()> {
        let now = Instant::now();
        if self.first {
            settle_starts()?;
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
        self.hand_over(heartbeat)?;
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
}
