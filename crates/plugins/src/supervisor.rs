//! Plugin process supervision (`Supervisor`), restart backoff, readiness gates, and drain handover.

use crate::config::{Plugin, Plugins, configured, enabled_plugins};
use crate::demand;
use crate::manifest::Manifest;
use crate::started::{self, Started};
use crate::supervision::Supervision;
use anyhow::{Context, Result};
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use vendetta_protocol::SOCKET_ENV;
use vendetta_protocol_rt::{
    error_line, last_error_file,
    plugin_programs::{PROGRAMS_ENV, Programs},
    take_last_error,
};

const CONFIG_ENV: &str = "VENDETTA_CONFIG";
/// The folder a plugin whose table names `state` keeps those files in.
const STATE_ENV: &str = "VENDETTA_PLUGIN_STATE";
const FIRST_RESTART: Duration = Duration::from_secs(1);
const LAST_RESTART: Duration = Duration::from_secs(60);
/// How long one of Vendetta's own harness plugins may run without declaring its harness
/// before it starts again: twice as long after each time, [`DECLARES_DOUBLED`] times at most.
const DECLARES: Duration = Duration::from_secs(60);
const DECLARES_DOUBLED: u32 = 4;
/// A plugin that stayed up this long starts its backoff over.
const STABLE: Duration = Duration::from_secs(60);
/// After this many unstable starts in a row, a plugin that runs once for the fleet is left to
/// another computer for [`job_backoff`].
const JOB_FAILS: u32 = 3;
const JOB_BACKOFF: Duration = Duration::from_secs(10 * 60);
/// How often the thread of a plugin that runs under a grant looks at it: a computer that wakes
/// from sleep finds it ended, and no bell rings for that.
const GRANT_CHECK: Duration = Duration::from_secs(1);

fn first_restart() -> Duration {
    vendetta_protocol::deadline("PLUGIN_RESTART", FIRST_RESTART)
}

fn stable() -> Duration {
    vendetta_protocol::timer("PLUGIN_STABLE", STABLE)
}

fn job_backoff() -> Duration {
    vendetta_protocol::timer("JOB_BACKOFF", JOB_BACKOFF)
}
const POLL: Duration = Duration::from_millis(100);
/// How long a supervising thread sleeps with nothing to wake it: its plugin's
/// exit and a stop or restart wake it at once.
const IDLE_CHECK: Duration = Duration::from_secs(5);

/// Wakes a supervising thread when its plugin's stop or restart changes, or it is asked for:
/// an eventfd on Linux, a sleep of [`POLL`] elsewhere.
pub(crate) struct Bell(Option<std::os::fd::OwnedFd>);

impl Bell {
    pub(crate) fn new() -> Self {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::FromRawFd;
            // SAFETY: eventfd takes no pointers; a new descriptor has one owner.
            let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
            if fd >= 0 {
                return Self(Some(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) }));
            }
        }
        Self(None)
    }

    pub(crate) fn ring(&self) {
        if let Some(fd) = &self.0 {
            use std::os::fd::AsRawFd;
            let one = 1u64;
            // SAFETY: writes the eight bytes of `one` to the eventfd it owns.
            unsafe { libc::write(fd.as_raw_fd(), (&raw const one).cast(), 8) };
        }
    }

    /// Until rung, `exits` ends, or `most` passes; a sleep of at most
    /// [`POLL`] without an eventfd.
    fn wait(&self, exits: Option<&Exits>, most: Duration) {
        use std::os::fd::AsRawFd;
        let Some(fd) = &self.0 else {
            thread::sleep(most.min(POLL));
            return;
        };
        let mut fds = vec![libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        if let Some(exits) = exits {
            fds.push(libc::pollfd {
                fd: exits.0.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let timeout = i32::try_from(most.as_millis()).unwrap_or(i32::MAX);
        // SAFETY: `fds` lives across the call and holds its length.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        let mut count = 0u64;
        // SAFETY: reads eight bytes into `count`; nonblocking, so an unrung bell returns at once.
        unsafe { libc::read(fd.as_raw_fd(), (&raw mut count).cast(), 8) };
    }
}

/// A child's pidfd, readable once it exits (Linux).
struct Exits(std::os::fd::OwnedFd);

impl Exits {
    fn of(pid: u32) -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::FromRawFd;
            let pid = libc::pid_t::try_from(pid).ok()?;
            // SAFETY: pidfd_open takes no pointers; the child is ours and unreaped.
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
            if fd >= 0 {
                return Some(Self(unsafe {
                    std::os::fd::OwnedFd::from_raw_fd(fd as i32)
                }));
            }
        }
        let _ = pid;
        None
    }
}
/// Time for a plugin to finish in-flight work after stdin closes and SIGTERM.
pub const SHUTDOWN: Duration = Duration::from_secs(20);

/// Tells [`demand`] which plugins supervisor `id` enabled, which run on demand,
/// and which are Vendetta's own programs.
fn set_on_demand(id: u64, plugins: &Plugins) {
    let names = |keep: &dyn Fn(&str, &crate::config::Plugin) -> bool| {
        enabled_plugins(plugins)
            .filter(|(name, plugin)| keep(name, plugin))
            .map(|(name, _)| name.clone())
            .collect()
    };
    demand::set(
        id,
        demand::Set {
            all: names(&|_, _| true),
            on_demand: names(&|name, plugin| plugin.manifest(name).on_demand),
            shipped: names(&|name, plugin| {
                plugin.command.is_none() && crate::manifest::shipped_manifest(name).is_some()
            }),
        },
    );
}

#[derive(Default)]
struct Slot {
    spawned: bool,
    running: bool,
    /// It waits for its job's grant, which another computer has.
    standby: bool,
    /// Why it is down, from when it ended by itself or did not start until it starts again.
    why: Option<String>,
}

/// One supervised plugin: what starts it, and the flags that end or restart it.
struct Entry {
    name: String,
    launch: Arc<Mutex<Launch>>,
    stop: Arc<AtomicBool>,
    restart: Arc<AtomicBool>,
    /// Rung with each change to `stop` or `restart`.
    bell: Arc<Bell>,
    slot: Arc<Mutex<Slot>>,
    thread: JoinHandle<()>,
}

/// What a reload changed among the plugins.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub started: Vec<String>,
    pub stopped: Vec<String>,
    pub restarted: Vec<String>,
}

/// Runs every enabled plugin: restarts it with backoff, tells the control
/// server which live processes it spawned, starts, stops, and restarts each
/// as a reloaded config says, and ends them with the worker.
pub struct Supervisor {
    id: u64,
    stop: Arc<AtomicBool>,
    supervision: Supervision,
    control: PathBuf,
    config: Option<PathBuf>,
    /// Set for every plugin it starts, beside the control socket and config.
    env: Vec<(String, String)>,
    /// The built-in `vendetta` commands, which no plugin command may take.
    builtins: Vec<String>,
    plugins: Vec<Entry>,
    /// Plugins a reload turned off, still ending.
    retiring: Vec<(String, JoinHandle<()>)>,
}

impl Supervisor {
    pub fn start(
        plugins: &Plugins,
        raw: &toml::Table,
        control: &Path,
        config_path: Option<&Path>,
        supervision: &Supervision,
        builtins: Vec<String>,
    ) -> Result<Self> {
        Self::start_with(
            plugins,
            raw,
            control,
            config_path,
            supervision,
            builtins,
            Vec::new(),
        )
    }

    /// [`Self::start`], with `env` set for every plugin: a coordinator's
    /// plugins keep their state apart from a worker's on the same box.
    pub fn start_with(
        plugins: &Plugins,
        raw: &toml::Table,
        control: &Path,
        config_path: Option<&Path>,
        supervision: &Supervision,
        builtins: Vec<String>,
        env: Vec<(String, String)>,
    ) -> Result<Self> {
        static IDS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut supervisor = Self {
            id: IDS.fetch_add(1, Ordering::Relaxed),
            stop: Arc::new(AtomicBool::new(false)),
            supervision: supervision.clone(),
            control: control.to_owned(),
            config: config_path.map(Path::to_owned),
            env,
            builtins,
            plugins: Vec::new(),
            retiring: Vec::new(),
        };
        set_on_demand(supervisor.id, plugins);
        for (name, plugin) in enabled_plugins(plugins) {
            supervisor.add(name, plugin, raw)?;
        }
        crate::commands::report(plugins, &supervisor.builtins);
        Ok(supervisor)
    }

    fn launch(&self, name: &str, plugin: &Plugin, table: Option<toml::Value>) -> Result<Launch> {
        Ok(Launch {
            name: name.to_owned(),
            table: started::with(name, table),
            manifest: plugin.manifest(name),
            argv: plugin.argv(name)?,
            job: plugin.job(name),
            control: self.control.clone(),
            config: self.config.clone(),
            env: self.env.clone(),
            state: (!plugin.state().is_empty()).then(|| {
                let folder = crate::state_folder(name, plugin.owner().as_deref());
                vendetta_protocol_rt::state_directory().join(folder)
            }),
        })
    }

    fn add(&mut self, name: &str, plugin: &Plugin, raw: &toml::Table) -> Result<()> {
        let table = table(raw, name, plugin.manifest(name));
        let launch = Arc::new(Mutex::new(self.launch(name, plugin, table)?));
        // A plugin turned off and on again starts once its last run ended.
        let previous = self
            .retiring
            .iter()
            .position(|(retiring, _)| retiring == name)
            .map(|index| self.retiring.remove(index).1);
        let slot = Arc::new(Mutex::new(Slot::default()));
        let (stop, restart) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let bell = Arc::new(Bell::new());
        let run = Run {
            launch: launch.clone(),
            supervision: self.supervision.clone(),
            slot: slot.clone(),
            stop: [self.stop.clone(), stop.clone()],
            restart: restart.clone(),
            bell: bell.clone(),
        };
        demand::rings(name, &bell);
        let thread = vendetta_instance::Builder::new()
            .name(format!("plugin-{name}"))
            .spawn(move || {
                if let Some(previous) = previous {
                    let _ = previous.join();
                }
                supervise(&run);
            })?;
        self.plugins.push(Entry {
            name: name.to_owned(),
            launch,
            stop,
            restart,
            bell,
            slot,
            thread,
        });
        Ok(())
    }

    /// Brings the plugins in line with `config`: starts those turned on,
    /// stops those turned off or removed, and restarts those whose table in
    /// `raw` changed, or every one when `shared` (sections all plugins read)
    /// changed. A plugin that cannot be started is left out and reported.
    pub fn apply(
        &mut self,
        plugins: &Plugins,
        raw: &toml::Table,
        shared: bool,
    ) -> (Changes, Vec<String>) {
        let mut changes = Changes::default();
        let mut errors = Vec::new();
        set_on_demand(self.id, plugins);
        self.reap();
        crate::commands::report(plugins, &self.builtins);
        let mut index = 0;
        while index < self.plugins.len() {
            let name = self.plugins[index].name.clone();
            let Some(plugin) = configured(plugins, &name).filter(|plugin| plugin.enabled) else {
                let entry = self.plugins.remove(index);
                entry.stop.store(true, Ordering::Release);
                entry.bell.ring();
                self.retiring.push((name.clone(), entry.thread));
                changes.stopped.push(name);
                continue;
            };
            let table = table(raw, &name, plugin.manifest(&name));
            let changed = *self.plugins[index].launch.lock().unwrap().table != table;
            if shared || changed {
                match self.launch(&name, plugin, table) {
                    Ok(launch) => {
                        let entry = &mut self.plugins[index];
                        *entry.launch.lock().unwrap() = launch;
                        entry.restart.store(true, Ordering::Release);
                        entry.bell.ring();
                        changes.restarted.push(name);
                    }
                    Err(error) => errors.push(format!("plugins.{name}: {error:#}")),
                }
            }
            index += 1;
        }
        for (name, plugin) in enabled_plugins(plugins) {
            if self.plugins.iter().any(|entry| &entry.name == name) {
                continue;
            }
            match self.add(name, plugin, raw) {
                Ok(()) => changes.started.push(name.clone()),
                Err(error) => errors.push(format!("plugins.{name}: {error:#}")),
            }
        }
        // One held anew may have to start again.
        for entry in &self.plugins {
            entry.bell.ring();
        }
        for names in [
            &mut changes.started,
            &mut changes.stopped,
            &mut changes.restarted,
        ] {
            names.sort();
        }
        (changes, errors)
    }

    /// Starts those of `names` it runs again now, whatever their backoff.
    pub fn restart(&self, names: &[String]) {
        for entry in self.plugins.iter().filter(|e| names.contains(&e.name)) {
            entry.restart.store(true, Ordering::Release);
            entry.bell.ring();
        }
    }

    /// Forgets plugins that finished ending.
    fn reap(&mut self) {
        let (ended, running) = std::mem::take(&mut self.retiring)
            .into_iter()
            .partition(|(_, thread)| thread.is_finished());
        self.retiring = running;
        for (_, thread) in ended {
            let _ = thread.join();
        }
    }

    /// `starting` until the plugin reports, then what it reported; a plugin
    /// that is not running is `unavailable`.
    pub fn states(&self) -> BTreeMap<String, String> {
        self.plugins
            .iter()
            .map(|plugin| {
                let slot = plugin.slot.lock().unwrap();
                let state = if slot.standby {
                    "standby".to_owned()
                } else if !slot.spawned {
                    "starting".to_owned()
                } else if !slot.running {
                    "unavailable".to_owned()
                } else {
                    self.supervision
                        .health(&plugin.name)
                        .unwrap_or_else(|| "starting".to_owned())
                };
                (plugin.name.clone(), state)
            })
            .collect()
    }

    /// Why each plugin that ended by itself, or did not start, is down.
    pub fn reasons(&self) -> BTreeMap<String, String> {
        let why = |plugin: &Entry| plugin.slot.lock().unwrap().why.clone();
        self.plugins
            .iter()
            .filter_map(|plugin| Some((plugin.name.clone(), why(plugin)?)))
            .collect()
    }
}

/// The `[plugins.NAME]` table in `raw` as a change to it restarts the plugin:
/// as written, less its `keys` for a plugin that reads them again itself.
pub(crate) fn table(raw: &toml::Table, name: &str, manifest: Manifest) -> Option<toml::Value> {
    let mut table = raw.get("plugins")?.get(name).cloned()?;
    if manifest.live_keys
        && let Some(table) = table.as_table_mut()
    {
        table.remove("keys");
    }
    Some(table)
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        demand::forget(self.id);
        self.stop.store(true, Ordering::Release);
        for plugin in &self.plugins {
            plugin.bell.ring();
        }
        for plugin in self.plugins.drain(..) {
            let _ = plugin.thread.join();
        }
        for (_, thread) in self.retiring.drain(..) {
            let _ = thread.join();
        }
    }
}

#[derive(Clone)]
struct Launch {
    name: String,
    /// Its `[plugins.NAME]` table as loaded, to tell when it changes. The supervising
    /// thread's own copy of the launch holds the table of the process that runs.
    table: Arc<Started>,
    manifest: Manifest,
    argv: Vec<String>,
    /// The job whose grant it runs under.
    job: Option<String>,
    control: PathBuf,
    config: Option<PathBuf>,
    env: Vec<(String, String)>,
    /// The folder of the files its table says go along.
    state: Option<PathBuf>,
}

/// What one plugin's supervising thread holds.
struct Run {
    launch: Arc<Mutex<Launch>>,
    supervision: Supervision,
    slot: Arc<Mutex<Slot>>,
    /// The worker's stop, and this plugin's own.
    stop: [Arc<AtomicBool>; 2],
    restart: Arc<AtomicBool>,
    bell: Arc<Bell>,
}

impl Run {
    fn stopping(&self) -> bool {
        self.stop.iter().any(|stop| stop.load(Ordering::Acquire))
    }
}

fn supervise(run: &Run) {
    let last_error = {
        let launch = run.launch.lock().unwrap();
        last_error_file(&launch.control, &launch.name)
    };
    if let Some(folder) = last_error.parent() {
        let _ = vendetta_protocol_rt::private_state_directory(folder);
    }
    let mut delay = first_restart();
    let mut allow_scope = true;
    // Its starts in a row that ran out of time to declare.
    let mut late = 0;
    // Consecutive unstable starts or spawn failures of a plugin with a job, and the job it
    // leaves to another computer after JOB_FAILS of them, until when.
    let mut job_fails: u32 = 0;
    let mut job_left: Option<(String, Instant)> = None;
    while !run.stopping() {
        if let Some((job, until)) = job_left.take() {
            while Instant::now() < until && !run.stopping() && !run.restart.load(Ordering::Acquire)
            {
                run.bell.wait(
                    None,
                    until
                        .saturating_duration_since(Instant::now())
                        .min(IDLE_CHECK),
                );
            }
            if run.stopping() {
                break;
            }
            if let Some((grants, job)) = run.supervision.grants(Some(&job)) {
                grants.failed(job, Duration::ZERO);
            }
            job_fails = 0;
            delay = first_restart();
            allow_scope = true;
        }
        // This run reads the launch as it is now, so any restart asked so far is in it.
        if run.restart.swap(false, Ordering::AcqRel) {
            job_fails = 0;
            delay = first_restart();
            allow_scope = true;
        }
        let started = Instant::now();
        let launch = run.launch.lock().unwrap().clone();
        let supervision = &run.supervision;
        let grants = supervision.grants(launch.job.as_deref());
        // How long it may run on without another word.
        let left = || match grants {
            Some((grants, job)) => grants.left(job),
            None => Some(Duration::MAX),
        };
        // Where a plugin runs changes with no bell: it looks each POLL. So does a grant that
        // runs out, at the latest as it does.
        let check = |idle: Duration| {
            if supervision.may_run_elsewhere(&launch.name) {
                return POLL;
            }
            match left() {
                Some(Duration::MAX) => idle,
                None if grants.is_none() => idle,
                None => idle.min(GRANT_CHECK),
                Some(left) => idle.min(GRANT_CHECK).min(left),
            }
        };
        let granted = || {
            left().is_some()
                && supervision.runs_here(&launch.name)
                && supervision.placed(&launch.name)
        };
        let wanted = || !launch.manifest.on_demand || demand::wanted(&launch.name);
        let runs = || granted() && wanted();
        // Another worker holds its job, another process runs it for this
        // worker, or nothing asks for it: it waits, not started, until it runs here.
        if !runs() {
            {
                let mut slot = run.slot.lock().unwrap();
                slot.standby = true;
                slot.why = None;
            }
            // An ask, a grant, a stop and a restart ring the bell.
            while !runs() && !run.stopping() && !run.restart.load(Ordering::Acquire) {
                run.bell.wait(None, check(IDLE_CHECK));
            }
            run.slot.lock().unwrap().standby = false;
            delay = first_restart();
            allow_scope = true;
            continue;
        }
        // After the ask that starts it, so that ask never reads as a later one.
        let spawning = Instant::now();
        // Its declaration was dropped as it ran: a process declares once, as it starts.
        let dropped = || demand::held(&launch.name).is_some_and(|since| since > spawning);
        // Another's plugin may declare when it likes, or go on without.
        let limit = crate::manifest::shipped_manifest(&launch.name)
            .map(|_| vendetta_protocol::deadline("DECLARES", DECLARES) * 2u32.pow(late));
        let overdue = || {
            limit.is_some_and(|limit| spawning.elapsed() >= limit)
                && demand::held(&launch.name).is_some()
        };
        // Taken in one step with the look: a grant given up since is not started under, nor
        // released while this one runs.
        if let Some((grants, job)) = grants
            && !grants.starts(job)
        {
            run.bell.wait(None, POLL);
            continue;
        }
        let ended_job = || {
            if let Some((grants, job)) = grants {
                grants.ended(job);
            }
        };
        let mut failed_start = false;
        match spawn(&launch, supervision, allow_scope) {
            Ok((child, stdin, pid, start, ack, used_scope)) => {
                {
                    let mut slot = run.slot.lock().unwrap();
                    slot.spawned = true;
                    slot.running = true;
                    slot.why = None;
                }
                let idle = if launch.manifest.on_demand {
                    IDLE_CHECK.min(demand::idle() / 2)
                } else {
                    IDLE_CHECK
                };
                let ended = wait(
                    child,
                    stdin,
                    ack,
                    &run.bell,
                    || check(idle),
                    || {
                        run.stopping()
                            || run.restart.load(Ordering::Acquire)
                            || !runs()
                            || dropped()
                            || overdue()
                    },
                    || {
                        (!run.stop[0].load(Ordering::Acquire)
                            && !run.restart.load(Ordering::Acquire)
                            && (!runs() || run.stop[1].load(Ordering::Acquire)))
                        .then(|| vendetta_handover::login_proxy_socket(&launch.name))
                    },
                    || grants.map_or(SHUTDOWN, |(grants, job)| grants.to_end(job)),
                );
                supervision.revoke(pid, &start);
                supervision.forget_health(&launch.name);
                ended_job();
                let left = take_last_error(&last_error, pid);
                let by_itself = ended.is_some();
                {
                    let mut slot = run.slot.lock().unwrap();
                    slot.running = false;
                    slot.why = ended.map(|how| left.unwrap_or(how));
                }
                if by_itself {
                    eprintln!("Plugin {} exited; restarting", launch.name);
                    if used_scope && started.elapsed() < Duration::from_secs(2) {
                        // A systemd-run failure after spawn exits almost immediately
                        // (e.g. broken user bus); retry plainly with setsid at once.
                        allow_scope = false;
                        continue;
                    }
                    failed_start = started.elapsed() < stable();
                    if !failed_start {
                        job_fails = 0;
                    }
                } else {
                    allow_scope = true;
                    if started.elapsed() >= stable() {
                        job_fails = 0;
                    }
                }
            }
            Err(error) => {
                ended_job();
                eprintln!("Plugin {} did not start: {error:#}", launch.name);
                let mut slot = run.slot.lock().unwrap();
                slot.spawned = true;
                slot.why = Some(error_line(&format!("it did not start: {error:#}")));
                failed_start = true;
            }
        }
        // A restart the config asked for starts it again at once, with its backoff over.
        if run.restart.load(Ordering::Acquire) {
            eprintln!("Plugin {}: config changed; restarted", launch.name);
            job_fails = 0;
            delay = first_restart();
            allow_scope = true;
            continue;
        }
        // After JOB_FAILS unstable starts in a row another computer may keep the job.
        if failed_start && let Some((grants, job)) = grants {
            job_fails += 1;
            if job_fails >= JOB_FAILS && grants.failed(job, job_backoff()) {
                eprintln!(
                    "Plugin {}: failed {job_fails} times in a row; left to another computer for {} s",
                    launch.name,
                    job_backoff().as_secs()
                );
                job_left = Some((job.to_owned(), Instant::now() + job_backoff()));
                continue;
            }
        }
        // A grant that ended stops it on purpose: it waits for the next.
        if !granted() {
            if supervision.runs_here(&launch.name) {
                eprintln!(
                    "Plugin {}: no longer granted to this computer; stopped",
                    launch.name
                );
            } else {
                eprintln!("Plugin {}: runs elsewhere now; stopped", launch.name);
            }
            delay = first_restart();
            allow_scope = true;
            continue;
        }
        if !wanted() {
            eprintln!("Plugin {}: unused for a while; stopped", launch.name);
            delay = first_restart();
            allow_scope = true;
            continue;
        }
        let dropped = dropped();
        if dropped || overdue() {
            late = if dropped {
                0
            } else {
                (late + 1).min(DECLARES_DOUBLED)
            };
            eprintln!(
                "Plugin {}: has not declared its harness; restarted",
                launch.name
            );
            delay = first_restart();
            allow_scope = true;
            continue;
        }
        if started.elapsed() >= stable() {
            delay = first_restart();
            allow_scope = true;
        }
        let until = Instant::now() + delay;
        while Instant::now() < until && !run.stopping() && !run.restart.load(Ordering::Acquire) {
            run.bell.wait(
                None,
                until
                    .saturating_duration_since(Instant::now())
                    .min(IDLE_CHECK),
            );
        }
        delay = (delay * 2).min(LAST_RESTART);
    }
    if run.stop[1].load(Ordering::Acquire)
        && !run.stop[0].load(Ordering::Acquire)
        && run.launch.lock().unwrap().manifest.drain_on_stop
    {
        let name = run.launch.lock().unwrap().name.clone();
        let _ = std::fs::remove_file(vendetta_handover::login_proxy_socket(&name));
    }
}

/// Start the plugin and trust exactly that process before it can act.
///
/// The shell only holds the process at a barrier: it reads one line from the
/// stdin pipe, then replaces itself with the plugin (same pid and start time),
/// so the worker can register that identity before any request. The argv is
/// passed as positional parameters, never parsed by the shell.
type HandoverAck = Option<(std::os::unix::net::UnixListener, PathBuf)>;

fn build_plugin_command(
    launch: &Launch,
    ack_path: Option<&Path>,
    scoped: bool,
) -> std::process::Command {
    let mut command = vendetta_instance::command("/bin/sh");
    command
        .args(["-c", "read -r _ && exec \"$0\" \"$@\""])
        .args(&launch.argv)
        .env(SOCKET_ENV, &launch.control);
    if let Some(ack_path) = ack_path {
        command.env(vendetta_protocol_rt::HANDOVER_ACK_ENV, ack_path);
    }
    command.env(
        vendetta_protocol_rt::LAST_ERROR_ENV,
        last_error_file(&launch.control, &launch.name),
    );
    if let Some(config) = &launch.config {
        command.env(CONFIG_ENV, config);
    }
    command.envs(launch.env.iter().map(|(key, value)| (key, value)));
    if let Some(folder) = &launch.state {
        if let Err(error) = vendetta_protocol_rt::private_state_directory(folder) {
            eprintln!("Plugin {}: {error:#}", launch.name);
        }
        command.env(STATE_ENV, folder);
    }
    let programs = Programs::of((*launch.table).as_ref());
    command.env(PROGRAMS_ENV, programs.text());
    let mut command = if scoped {
        vendetta_instance::own_unit(command, &format!("plugin-{}", launch.name))
    } else {
        command
    };
    if launch.manifest.drain_on_stop {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: setsid puts the draining proxy into its own session so
            // non-systemd supervisors (such as macOS launchd) and fallback
            // plain spawns do not share the parent's process group.
            unsafe {
                command.pre_exec(|| {
                    let _ = libc::setsid();
                    Ok(())
                });
            }
        }
    }
    command.stdin(Stdio::piped());
    command
}

fn spawn_once(
    launch: &Launch,
    supervision: &Supervision,
    ack_path: Option<&Path>,
    scoped: bool,
) -> Result<(Child, ChildStdin, u32, String)> {
    let mut child = build_plugin_command(launch, ack_path, scoped)
        .spawn()
        .context("Start plugin")?;
    let pid = child.id();
    let start = vendetta_protocol_rt::process::process_start(pid);
    let mut stdin = child.stdin.take().context("Missing plugin stdin")?;
    let released = if start.is_empty() {
        Err(anyhow::anyhow!("Plugin exited before it was registered"))
    } else {
        supervision.trust(&launch.name, launch.manifest, pid, start.clone());
        stdin.write_all(b"\n").context("Release plugin")
    };
    if let Err(error) = released {
        supervision.revoke(pid, &start);
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok((child, stdin, pid, start))
}

fn spawn(
    launch: &Launch,
    supervision: &Supervision,
    allow_scope: bool,
) -> Result<(Child, ChildStdin, u32, String, HandoverAck, bool)> {
    let ack = if launch.manifest.drain_on_stop
        && let Some(dir) = launch.control.parent()
    {
        static NEXT_ACK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let _ = std::fs::create_dir_all(dir);
        let seq = NEXT_ACK.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("h-{}-{seq}.sock", std::process::id()));
        let listener = vendetta_handover::bind_handover(&path)?;
        listener.set_nonblocking(true)?;
        Some((listener, path))
    } else {
        None
    };
    let ack_path = ack.as_ref().map(|(_, path)| path.as_path());
    let want_scope =
        allow_scope && launch.manifest.drain_on_stop && vendetta_instance::scopes_work();
    let (attempt, used_scope) = match spawn_once(launch, supervision, ack_path, want_scope) {
        Err(error) if want_scope => {
            eprintln!(
                "Plugin {}: scoped spawn failed ({error:#}); falling back to plain setsid",
                launch.name
            );
            (spawn_once(launch, supervision, ack_path, false), false)
        }
        other => (other, want_scope),
    };
    match attempt {
        Ok((child, stdin, pid, start)) => Ok((child, stdin, pid, start, ack, used_scope)),
        Err(error) => {
            if let Some((_, ack_path)) = ack {
                let _ = std::fs::remove_file(ack_path);
            }
            Err(error)
        }
    }
}

/// Wait for the plugin to exit. On shutdown, close its stdin, ask it to
/// terminate, and kill it only after the grace period, [`SHUTDOWN`] or what `to_end` leaves,
/// unless it acknowledges handover/drain. Returns how the plugin ended by itself, or none where it was stopped.
#[allow(clippy::too_many_arguments)]
pub(crate) fn wait(
    mut child: Child,
    mut stdin: ChildStdin,
    ack: HandoverAck,
    bell: &Bell,
    check: impl Fn() -> Duration,
    stop: impl Fn() -> bool,
    // The handover socket no replacement takes, where it is to stand by.
    standby: impl Fn() -> Option<PathBuf>,
    to_end: impl Fn() -> Duration,
) -> Option<String> {
    let exits = Exits::of(child.id());
    loop {
        let ended = match child.try_wait() {
            Ok(Some(status)) => Some(format!("it ended with {status}")),
            Ok(None) => None,
            Err(error) => Some(format!("it ended: {error}")),
        };
        if ended.is_some() {
            if let Some((_, ack_path)) = ack {
                let _ = std::fs::remove_file(ack_path);
            }
            return ended;
        }
        // Taken before the look: a grant that runs out between them still ends the pause.
        let pause = check();
        if stop() {
            break;
        }
        match &exits {
            Some(exits) => bell.wait(Some(exits), pause),
            None => thread::sleep(POLL),
        }
    }
    if let Some(socket) = standby() {
        let _ = stdin.write_all(b"standby\n");
        if ack.is_some() {
            let _ = std::fs::remove_file(socket);
        }
    }
    drop(stdin);
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    // The child is ours and not yet reaped, so its pid cannot name another process.
    unsafe { kill(child.id() as i32, 15) };
    let deadline = Instant::now() + SHUTDOWN;
    while Instant::now() < deadline && !to_end().is_zero() {
        if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
            if let Some((_, ack_path)) = ack {
                let _ = std::fs::remove_file(ack_path);
            }
            return None;
        }
        if let Some((listener, ack_path)) = &ack
            && let Ok((stream, _)) = listener.accept()
        {
            use std::io::Read;
            let _ = stream.set_nonblocking(false);
            if !vendetta_protocol_rt::process::peer(&stream)
                .is_ok_and(|(_, uid)| uid == vendetta_protocol_rt::process::uid())
            {
                continue;
            }
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let mut byte = [0u8; 1];
            let _ = (&stream).read_exact(&mut byte);
            let _ = std::fs::remove_file(ack_path);
            let _ = vendetta_instance::Builder::new()
                .name("plugin-drain-reap".into())
                .spawn(move || {
                    let _ = child.wait();
                });
            return None;
        }
        thread::sleep(Duration::from_millis(20));
    }
    if let Some((_, ack_path)) = ack {
        let _ = std::fs::remove_file(ack_path);
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}
