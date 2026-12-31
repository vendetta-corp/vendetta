//! An owned worker in the test process, for the tests that once drove one
//! from Python: the worker's control in process ([`World::owner`],
//! [`World::agent`]), fixture agents as real processes outside every tmux
//! server ([`World::spawn`]), and their status records written directly.

use crate::control::methods::Control;
use serde_json::{Value, json};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use vendetta_agents::agents::owner::{Gate, Owner};

mod auto_delete;
mod command_feed;
mod control;
pub(crate) mod coordinator;
mod create_interrupted;
pub(crate) mod create_photos;
mod ephemeral;
mod group_chats;
mod group_members;
mod group_people;
mod held_restart;
mod late_session;
mod owner_agents;
mod owner_run;
mod peer_team_updates;
pub(crate) mod people;
pub(crate) mod people_overview;
mod placement;
mod plain_terminal;
mod project_file;
mod project_file_idle;
mod prompt_lines;
mod remote_services_people;
pub(crate) mod sandbox;
mod sandbox_agents;
mod sandbox_chats;
mod sandbox_declared_recreate;
mod sandbox_host_agents;
mod sandbox_host_calls;
mod sandbox_link;
mod sandbox_project_file;
mod sandbox_reach;
mod sandbox_recreate;
mod sandbox_schedules;
mod sandbox_stopped;
mod sandbox_team_updates;
mod secrets;
mod secrets_people;
mod shared_confirmed;
mod sharing_store;
mod team_create;
mod team_relay;
mod teams;
mod tests;
pub(crate) mod worker;
pub(crate) mod worker_agents;
mod workflow_agents;
mod workflow_delivery;
mod workflows;

/// This test binary, as this process runs it: its file may be gone, as a
/// build in the same target folder replaces it while tests still run, and a
/// fixture started from its path would then never start.
pub(crate) fn own_program() -> PathBuf {
    if cfg!(target_os = "macos") {
        return std::env::current_exe().unwrap();
    }
    PathBuf::from(format!("/proc/{}/exe", std::process::id()))
}

/// This test binary as a program whose process is named `name`: a link in
/// `dir`. macOS names a process after what a symlink points to, and gives a
/// hard link's path as any of its names, so there it is a copy, beside the
/// binary: one for every test of a build, as macOS reads a new program whole
/// before it first starts, seconds for one this large, many on a busy machine.
/// Whoever makes it starts it once, so no test's wait for an agent has that in it.
pub(crate) fn own_program_named(dir: &Path, name: &str) -> PathBuf {
    if !cfg!(target_os = "macos") {
        let program = dir.join(name);
        let _ = std::fs::remove_file(&program);
        std::os::unix::fs::symlink(own_program(), &program).unwrap();
        return program;
    }
    use std::os::unix::fs::MetadataExt;
    /// Of the folder of one build's copies, before its inode and time.
    const COPIES: &str = "world-programs-";
    let own = own_program();
    let built = own.metadata().unwrap();
    let beside = own.parent().unwrap();
    let copies = beside.join(format!(
        "{COPIES}{}-{}-{}",
        built.ino(),
        built.mtime(),
        built.mtime_nsec()
    ));
    let program = copies.join(name);
    let started = copies.join(format!("{name}.started"));
    if started.exists() {
        return program;
    }
    // Those of builds no test runs from any more.
    let old = |entry: &std::fs::DirEntry| {
        let hour = std::time::Duration::from_secs(60 * 60);
        let made = entry.metadata().and_then(|folder| folder.modified());
        entry.file_name().to_string_lossy().starts_with(COPIES)
            && entry.path() != copies
            && made.is_ok_and(|made| made.elapsed().is_ok_and(|age| age > hour))
    };
    for entry in std::fs::read_dir(beside).unwrap().flatten().filter(old) {
        let _ = std::fs::remove_dir_all(entry.path());
    }
    std::fs::create_dir_all(&copies).unwrap();
    // One test makes it, whole once it has its name.
    let making = std::fs::File::create(copies.join("making")).unwrap();
    making.lock().unwrap();
    if !started.exists() {
        let part = copies.join(format!("{name}.part"));
        std::fs::copy(own, &part).unwrap();
        std::fs::rename(&part, &program).unwrap();
        // Under its last name: a renamed program is read again. It runs no test.
        let ran = std::process::Command::new(&program)
            .args(["--exact", "none"])
            .stdout(std::process::Stdio::null())
            .status();
        assert!(ran.unwrap().success(), "{program:?} does not start");
        std::fs::File::create(&started).unwrap();
    }
    program
}

/// Writes `dir/launch-fixture`, the fixture harness's program for the calling
/// thread's instance's worker, and gives its path.
pub(crate) fn fixture_launcher(dir: &Path) -> PathBuf {
    // The fixture harness's program: a script that notes its arguments
    // and runs this binary as the agent, named as the harness detects it.
    let agent = dir.join("agent");
    std::fs::create_dir_all(&agent).unwrap();
    let program = own_program_named(&agent, vendetta_layers_testing::fixture::ID);
    let launcher = dir.join("launch-fixture");
    let state = PathBuf::from(vendetta_protocol_rt::dirs::var_os("XDG_STATE_HOME").unwrap());
    let quote = |path: &Path| format!("'{}'", path.display());
    std::fs::write(
        &launcher,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > {dir}/args-$$\n\
             case \" $* \" in *\" --resume \"*) ;; *) [ -e {dir}/vanish ] && \
             {{ printf x >> {dir}/vanished; exit 1; }} ;; esac\n\
             program={program}\n\
             case \" $* \" in *\" --resume \"*) [ -e {dir}/ends ] && program={unnamed} ;; esac\n\
             export XDG_STATE_HOME={state} {DIR}={dir} {NATIVE}={native} {HOOKS}={hooks}{control}\n\
             unset TMUX TMUX_PANE\n\
             exec \"$program\" --exact world::tests::fixture_agent --nocapture\n",
            dir = quote(dir),
            state = quote(&state),
            native = quote(&vendetta_agents::agents::interactive::directory().unwrap()),
            hooks = quote(&vendetta_agents::agents::hooks::directory()),
            program = quote(&program),
            // Under its own name no listing takes it for an agent.
            unnamed = quote(&own_program()),
            DIR = AGENT_DIR,
            NATIVE = AGENT_NATIVE,
            HOOKS = AGENT_HOOKS,
            // Its calls reach this worker, whatever runtime folder its pane has.
            control = vendetta_protocol_rt::socket_path()
                .map(|socket| format!(" {AGENT_CONTROL}={}", quote(&socket)))
                .unwrap_or_default(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(
        &launcher,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    launcher
}

/// A fixture agent: a real process named as the fixture harness detects it.
pub(crate) struct Agent {
    _terminal: Option<OwnedFd>,
    pub(crate) pid: u32,
    pub(crate) start: String,
    pub(crate) session: String,
    /// The world's folder, where it logs what it takes.
    dir: PathBuf,
}

impl Agent {
    /// Ends it, if it still runs the process it started as.
    pub(crate) fn kill(&self) {
        if vendetta_protocol_rt::process::process_start(self.pid) == self.start {
            // SAFETY: a signal to the exact process this agent started.
            unsafe { libc::kill(self.pid as i32, libc::SIGKILL) };
        }
    }

    /// The texts its bridge took, in order: whole lines only, as it may be
    /// writing the next.
    pub(crate) fn received(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join(format!("input-{}.log", self.pid)))
            .unwrap_or_default()
            .split_inclusive('\n')
            .filter_map(|line| line.strip_suffix('\n'))
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// How many times its bridge was told to end a turn.
    pub(crate) fn interrupts(&self) -> usize {
        std::fs::read_to_string(self.dir.join(format!("interrupts-{}.log", self.pid)))
            .map_or(0, |text| text.lines().count())
    }

    /// The photos its bridge took, each `{mime_type, data}`, in order.
    pub(crate) fn photos(&self) -> Vec<Value> {
        std::fs::read_to_string(self.dir.join(format!("images-{}.log", self.pid)))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// It still runs the process it started as, whatever its name.
    pub(crate) fn alive_as_started(&self) -> bool {
        vendetta_protocol_rt::process::running_start(self.pid).as_deref() == Some(&self.start)
    }

    /// The arguments it was started with.
    pub(crate) fn args(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join(format!("args-{}", self.pid)))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// What it took, as one text.
    pub(crate) fn typed(&self) -> String {
        self.received().join("\n")
    }

    /// Its conversation key.
    pub(crate) fn key(&self) -> String {
        vendetta_protocol::conversation_key(
            "",
            vendetta_layers_testing::fixture::ID,
            0,
            "",
            &self.session,
        )
    }

    pub(crate) fn alive(&self) -> bool {
        self.alive_as_started()
            && vendetta_protocol_rt::process::info(self.pid)
                .is_some_and(|(_, name)| name == vendetta_layers_testing::fixture::ID)
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        self.kill();
    }
}

/// What a world's timers are multiplied by (`vendetta_protocol::scaled`):
/// its paces and delays run twenty times faster; deadlines keep real time.
pub(crate) const TIME_SCALE: f64 = 0.05;

pub(crate) struct World {
    pub(crate) dir: tempfile::TempDir,
    owner: std::cell::RefCell<Option<Control>>,
    agents: std::cell::RefCell<std::collections::HashMap<u32, Control>>,
    /// The coordinator's fleet installs an agent's `secret_run` card reads.
    installs: std::cell::RefCell<vendetta_protocol::rpc::coordinator::FleetInstalls>,
    terminals: Arc<vendetta_agents::terminals::terminal::Terminals>,
    /// The owned tmux server's socket, or a path no server listens on.
    pub(crate) socket: PathBuf,
    /// Ends the owned tmux server when the world drops or its test ends.
    tmux: Option<vendetta_layers_testing::reaper::OnExit>,
    server: std::cell::OnceCell<crate::control::server::Server>,
    /// The plugins its socket's server trusts.
    supervision: vendetta_plugins::Supervision,
}

impl Drop for World {
    fn drop(&mut self) {
        // Before `dir`, its socket's folder, goes.
        self.tmux.take();
    }
}

impl World {
    /// A worker with no tmux server: agents run outside every one.
    pub(crate) fn new() -> Self {
        Self::make(false)
    }

    /// A worker on a tmux server of its own, where it launches agents.
    pub(crate) fn with_tmux() -> Self {
        Self::make(true)
    }

    fn make(tmux: bool) -> Self {
        trace("the world starts", std::time::Instant::now());
        vendetta_instance::set_process_time_scale(TIME_SCALE);
        only_own_processes();
        vendetta_layers_testing::serve();
        crate::control::methods::install_handles();
        vendetta_projects::above::install();
        private(&vendetta_protocol_rt::state_directory());
        private(&vendetta_agents::agents::interactive::directory().unwrap());
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let socket = dir.path().join(if tmux { "tmux.sock" } else { "no-tmux" });
        fixture_launcher(dir.path());
        let terminals = vendetta_agents::terminals::terminal::open(Some(socket.clone())).unwrap();
        let world = Self {
            dir,
            owner: Default::default(),
            agents: Default::default(),
            installs: Default::default(),
            terminals,
            tmux: tmux.then(|| vendetta_layers_testing::reaper::OnExit::tmux(&socket).unwrap()),
            socket,
            server: Default::default(),
            supervision: Default::default(),
        };
        if tmux {
            world
                .tmux_command(&[
                    "-f",
                    "/dev/null",
                    "new-session",
                    "-d",
                    "-s",
                    "home",
                    "-x",
                    "160",
                    "-y",
                    "44",
                    "sleep 600",
                ])
                .unwrap();
        }
        world.configure("");
        world
    }

    /// A connection to the worker's control socket subscribed to `topics`;
    /// the socket's server starts with the first.
    pub(crate) fn events(
        &self,
        topics: &[vendetta_protocol::Topic],
    ) -> vendetta_protocol_rt::Client {
        let server = self.server.get_or_init(|| {
            crate::control::server::Server::start(self.socket.clone(), self.supervision.clone())
                .unwrap()
        });
        let client = vendetta_protocol_rt::Client::connect(server.path(), "world-events").unwrap();
        client.subscribe(topics).unwrap();
        client
    }

    /// A fixture agent the owner started in tmux session `session`'s new
    /// window `name`, in `cwd`, with conversation `conversation`.
    pub(crate) fn start(&self, session: &str, name: &str, cwd: &Path, conversation: &str) -> Agent {
        let command = format!(
            "exec env {AGENT_SESSION}={conversation} '{}'",
            self.dir.path().join("launch-fixture").display()
        );
        let cwd = cwd.to_str().unwrap();
        let exists = self
            .tmux_command(&["has-session", "-t", &format!("={session}")])
            .is_ok();
        let mut args = if exists {
            vec!["new-window", "-d", "-t", session]
        } else {
            vec!["new-session", "-d", "-s", session, "-x", "160", "-y", "44"]
        };
        args.extend(["-n", name, "-c", cwd, "-P", "-F", "#{pane_pid}", &command]);
        let pid = self.tmux_command(&args).unwrap().trim().parse().unwrap();
        self.agent_at(pid)
    }

    /// Live agents by conversation key.
    pub(crate) fn agents(&self) -> std::collections::HashMap<String, Value> {
        let listing = self.call("list_agents", json!({})).unwrap();
        listing["agents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|agent| {
                (
                    agent["conversation_key"].as_str().unwrap().to_owned(),
                    agent.clone(),
                )
            })
            .collect()
    }

    /// The agent a `create_agent` receipt names, once it runs.
    pub(crate) fn created(&self, receipt: &Value) -> Agent {
        let mut pid = None;
        wait("the created agent runs", || {
            pid = self.call("list_agents", json!({})).unwrap()["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|agent| agent["pane"] == receipt["pane"] && agent["session_id"] != "")
                .and_then(|agent| agent["pid"].as_u64());
            pid.is_some()
        });
        self.agent_at(pid.unwrap() as u32)
    }

    /// Runs tmux on the world's server.
    pub(crate) fn tmux_command(&self, args: &[&str]) -> anyhow::Result<String> {
        let output = vendetta_instance::command("tmux")
            .arg("-S")
            .arg(&self.socket)
            .args(args)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .output()?;
        anyhow::ensure!(
            output.status.success(),
            "tmux {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// The worker's state folder.
    pub(crate) fn state(&self) -> PathBuf {
        vendetta_protocol_rt::state_directory()
    }

    /// Writes `value` to `name` in the state folder, private, as the worker does.
    pub(crate) fn write(&self, name: &str, value: &Value) {
        let path = self.state().join(name);
        let mut folder = self.state();
        for part in Path::new(name).parent().unwrap().components() {
            folder.push(part);
            private(&folder);
        }
        std::fs::write(&path, value.to_string()).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .unwrap();
    }

    /// `name` in the state folder, read.
    pub(crate) fn read(&self, name: &str) -> Value {
        serde_json::from_slice(&std::fs::read(self.state().join(name)).unwrap()).unwrap()
    }

    /// Writes the config file the worker reads and applies it, as the
    /// worker does as it starts or reloads it.
    pub(crate) fn configure(&self, toml: &str) {
        let path = vendetta_base::config::default_path();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let base = format!(
            "{toml}\n[harnesses.fixture]\ncommand = [{launcher:?}]\n\
             [plugins.terminal-tmux]\nsocket = {socket:?}\n",
            launcher = self.dir.path().join("launch-fixture"),
            socket = self.socket,
        );
        std::fs::write(&path, base).unwrap();
        let config = vendetta_base::config::Config::load(None).unwrap();
        vendetta_agents::agents::master_start::configure(
            &config.master,
            Some(self.terminals.socket()),
            None,
        )
        .unwrap();
        vendetta_agents::agents::harnesses::configure(&config.harnesses);
        vendetta_agents::agents::terminal::configure(&config.launch);
        vendetta_agents::agents::terminal::configure_plugins(&config.plugins);
        vendetta_agents::agents::pictures::configure(&config.plugins);
        vendetta_agents::agents::relay::configure(&config.teams);
        vendetta_projects::workflows::configure(&config.workflows);
        vendetta_base::placement::configure(&config);
    }

    /// The worker's own handle, as its background threads open one.
    pub(crate) fn worker(&self) -> Box<dyn vendetta_agents::agents::handle::Handle> {
        vendetta_agents::agents::handle::open(
            self.terminals.clone(),
            vendetta_agents::agents::handle::Open {
                local_only: true,
                ..Default::default()
            },
        )
    }

    /// `list_history`'s entries by conversation key.
    pub(crate) fn history(&self) -> std::collections::HashMap<String, Value> {
        let listing = self.call("list_history", json!({"limit": 200})).unwrap();
        listing["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| {
                (
                    entry["conversation_key"].as_str().unwrap().to_owned(),
                    entry.clone(),
                )
            })
            .collect()
    }

    /// A git project folder under the world.
    pub(crate) fn project(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::create_dir_all(path.join(".git")).unwrap();
        path
    }

    /// The owner calls `method`, on one connection for the world.
    pub(crate) fn call(&self, method: &str, arguments: Value) -> anyhow::Result<Value> {
        let mut owner = self.owner.borrow_mut();
        let started = std::time::Instant::now();
        let result = owner
            .get_or_insert_with(|| Control::new(self.terminals.clone()).owner(Owner::Always))
            .call(method, arguments);
        trace(method, started);
        result
    }

    /// A secrets method, served as the worker's socket serves it: to the
    /// owner, or to `agent`.
    pub(crate) fn secret(
        &self,
        agent: Option<&Agent>,
        method: &str,
        arguments: Value,
    ) -> anyhow::Result<Value> {
        let secrets = vendetta_people::secrets::worker();
        secrets.install_owner_agents(Arc::new(crate::control::delegated::Card));
        let who = match agent {
            None => vendetta_secrets::Who::Owner,
            Some(agent) => {
                let mut agents = self.agents.borrow_mut();
                let listed = agents
                    .entry(agent.pid)
                    .or_insert_with(|| {
                        Control::new(self.terminals.clone())
                            .owner(Owner::Gate(Arc::new(Gate::new(agent.pid))))
                            .peer(agent.pid)
                    })
                    .calling_agent()
                    .ok_or_else(|| anyhow::anyhow!("{} is not listed", agent.pid))?;
                vendetta_secrets::Who::Agent(crate::control::server::agent_ref(&listed))
            }
        };
        let started = std::time::Instant::now();
        let stop = std::sync::atomic::AtomicBool::new(false);
        let result = match (method, agent, &who) {
            (
                vendetta_protocol::secrets::SECRET_RUN,
                Some(agent),
                vendetta_secrets::Who::Agent(by),
            ) => {
                let mut agents = self.agents.borrow_mut();
                let control = agents.get_mut(&agent.pid).expect("listed above");
                let installs = self.installs.borrow().clone();
                crate::control::owner_run::serve_with(
                    control,
                    secrets,
                    by,
                    arguments,
                    &stop,
                    &|_| Ok(installs.clone()),
                )
            }
            (vendetta_protocol::secrets::SECRET_RUN, ..) => {
                Err(anyhow::anyhow!("owner_only: secret_run is for agents"))
            }
            _ => vendetta_secrets::methods::serve(secrets, method, arguments, Ok(who), &stop),
        };
        trace(method, started);
        result
    }

    /// Stops its socket's server as the worker's stop does, once started:
    /// how long that took.
    pub(crate) fn stop_server(&mut self) -> std::time::Duration {
        let started = std::time::Instant::now();
        drop(self.server.take());
        started.elapsed()
    }

    /// Starts the worker's project-file reconciler, as its start does.
    pub(crate) fn reconcile(&self) {
        drop(self.events(&[]));
        let server = self.server.get().expect("started");
        vendetta_projects::projects::reconcile::start(
            self.socket.clone(),
            server.agent_watcher(),
            server.owner_project_alert(),
            Some(server.scans()),
        )
        .unwrap();
    }

    /// A repository at `name` on `main`, one commit in, its project file
    /// read from there.
    pub(crate) fn repo(&self, name: &str) -> PathBuf {
        let folder = self.dir.path().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        git(&folder, &["init", "-q"]);
        git(&folder, &["commit", "-q", "--allow-empty", "-m", "start"]);
        folder
    }

    /// A plugin this worker supervises calls `method`.
    pub(crate) fn call_as_plugin(&self, method: &str, arguments: Value) -> anyhow::Result<Value> {
        let started = std::time::Instant::now();
        let result = Control::new(self.terminals.clone())
            .supervised(|| true)
            .call(method, arguments);
        trace(method, started);
        result
    }

    /// `agent` calls `method`, on a connection of its own.
    pub(crate) fn call_as(
        &self,
        agent: &Agent,
        method: &str,
        arguments: Value,
    ) -> anyhow::Result<Value> {
        let mut agents = self.agents.borrow_mut();
        let started = std::time::Instant::now();
        let result = agents
            .entry(agent.pid)
            .or_insert_with(|| {
                Control::new(self.terminals.clone())
                    .owner(Owner::Gate(Arc::new(Gate::new(agent.pid))))
                    .peer(agent.pid)
            })
            .call(method, arguments);
        trace(method, started);
        result
    }

    /// A fixture agent running in `cwd` with conversation `session`, idle,
    /// outside every tmux server, as a person starts one in a terminal.
    pub(crate) fn spawn(&self, cwd: &Path, session: &str) -> Agent {
        // A terminal of its own, as an agent outside tmux has.
        let (master, slave) = pty();
        let pid = detached(
            &self.dir.path().join("launch-fixture"),
            cwd,
            &[(AGENT_SESSION, std::ffi::OsStr::new(session))],
            slave,
        );
        let mut agent = self.agent_at(pid);
        agent._terminal = Some(master);
        agent
    }

    /// The fixture agent `pid`, once it reported.
    pub(crate) fn agent_at(&self, pid: u32) -> Agent {
        let record = vendetta_agents::agents::hooks::directory().join(format!("{pid}.json"));
        wait("the agent reports", || record.exists());
        let record: Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
        let start = record["process_start"].as_str().unwrap().to_owned();
        let socket = vendetta_agents::agents::interactive::directory()
            .unwrap()
            .join(format!(
                "{}-{pid}-{start}.sock",
                vendetta_layers_testing::fixture::ID
            ));
        wait("the agent's bridge", || socket.exists());
        Agent {
            _terminal: None,
            pid,
            start,
            session: record["session_id"].as_str().unwrap().to_owned(),
            dir: self.dir.path().to_owned(),
        }
    }

    /// Changes `agent`'s status record, as its hooks would: `changes`
    /// merged in, `updated_ms` now unless it names one.
    pub(crate) fn status(&self, agent: &Agent, changes: Value) {
        self.status_of(agent.pid, changes);
    }

    /// As [`Self::status`], for the agent of process `pid`.
    pub(crate) fn status_of(&self, pid: u32, changes: Value) {
        write_status(
            &vendetta_agents::agents::hooks::directory().join(format!("{pid}.json")),
            changes,
        );
    }

    /// `agent` as `list_agents` lists it.
    pub(crate) fn listed(&self, agent: &Agent) -> Option<Value> {
        let listing = self.call("list_agents", json!({})).unwrap();
        listing["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["pid"] == agent.pid)
            .cloned()
    }
}

/// Merges `changes` into the status record at `path`, as an agent's hooks
/// would, `updated_ms` now unless it names one.
fn write_status(path: &Path, changes: Value) {
    let mut record: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    record["updated_ms"] = json!(chrono::Utc::now().timestamp_millis());
    record
        .as_object_mut()
        .unwrap()
        .extend(changes.as_object().unwrap().clone());
    let partial = path.with_extension("tmp");
    std::fs::write(&partial, record.to_string()).unwrap();
    std::fs::rename(partial, path).unwrap();
}

/// A new pseudo-terminal: its master and slave ends.
fn pty() -> (OwnedFd, OwnedFd) {
    let (mut master, mut slave) = (0, 0);
    // SAFETY: openpty writes the two descriptors it opens.
    let opened = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(opened, 0, "openpty");
    // SAFETY: both were just opened and are owned here alone.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    // macOS holds an ending process until its terminal's output is read, as every
    // terminal does. The read ends once the program's end of it closes.
    if cfg!(target_os = "macos") {
        let mut shown = std::fs::File::from(master.try_clone().unwrap());
        std::thread::spawn(move || std::io::copy(&mut shown, &mut std::io::sink()));
    }
    (master, slave)
}

/// Starts `program` in `cwd` on terminal `slave`, in a session of its own,
/// orphaned at once as an agent a person started elsewhere is: no ancestor
/// of this test (a tmux pane it may run in) is its. Its pid.
fn detached(program: &Path, cwd: &Path, set: &[(&str, &std::ffi::OsStr)], slave: OwnedFd) -> u32 {
    started(program, cwd, set, slave, true)
}

/// As [`detached`], but a child of this test, which holds its terminal's
/// master: as a shell is its terminal emulator's, so the worker finds the
/// holder by its parent, not a scan of every process. Reaped when it ends.
fn terminal_child(
    program: &Path,
    cwd: &Path,
    set: &[(&str, &std::ffi::OsStr)],
    slave: OwnedFd,
) -> u32 {
    let pid = started(program, cwd, set, slave, false);
    vendetta_instance::spawn(move || {
        let mut status = 0;
        // SAFETY: waits for this test's own child.
        unsafe { libc::waitpid(pid as i32, &mut status, 0) };
    });
    pid
}

fn started(
    program: &Path,
    cwd: &Path,
    set: &[(&str, &std::ffi::OsStr)],
    slave: OwnedFd,
    orphan: bool,
) -> u32 {
    use std::ffi::CString;
    let c = |bytes: &[u8]| CString::new(bytes).unwrap();
    let path = c(program.as_os_str().as_bytes());
    let argv = [path.clone()];
    let argv: Vec<*const libc::c_char> = argv
        .iter()
        .map(|arg| arg.as_ptr())
        .chain([std::ptr::null()])
        .collect();
    let mut environment: Vec<CString> = std::env::vars_os()
        .filter(|(name, _)| {
            // Of whoever runs this test, whose terminal is none of the World's.
            !matches!(name.to_str(), Some("TMUX" | "TMUX_PANE" | "SSH_CONNECTION"))
                && !set.iter().any(|(set, _)| name == *set)
        })
        .map(|(name, value)| {
            let mut pair = name.as_bytes().to_vec();
            pair.push(b'=');
            pair.extend_from_slice(value.as_bytes());
            c(&pair)
        })
        .collect();
    for (name, value) in set {
        let mut pair = name.as_bytes().to_vec();
        pair.push(b'=');
        pair.extend_from_slice(value.as_bytes());
        environment.push(c(&pair));
    }
    let envp: Vec<*const libc::c_char> = environment
        .iter()
        .map(|pair| pair.as_ptr())
        .chain([std::ptr::null()])
        .collect();
    let cwd = c(cwd.as_os_str().as_bytes());
    let tty = slave.as_raw_fd();
    let mut pipe = [0; 2];
    // SAFETY: pipe writes the two descriptors, which are this test's alone
    // until they close on exec.
    unsafe {
        assert_eq!(libc::pipe(pipe.as_mut_ptr()), 0);
        for fd in pipe {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
    }
    // SAFETY: between fork and exec or _exit, each child calls only
    // async-signal-safe functions on memory prepared above.
    unsafe {
        let middle = if orphan { libc::fork() } else { 0 };
        assert!(middle >= 0, "fork");
        if middle == 0 {
            let agent = libc::fork();
            if agent == 0 {
                // As a fresh login's program: whatever ran this test may have
                // ignored or blocked the signals a Stop sends.
                for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
                    libc::signal(signal, libc::SIG_DFL);
                }
                let mut none: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut none);
                libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
                libc::setsid();
                libc::dup2(tty, 0);
                libc::dup2(tty, 1);
                libc::dup2(tty, 2);
                libc::ioctl(0, libc::TIOCSCTTY as _, 0);
                libc::chdir(cwd.as_ptr());
                libc::execve(path.as_ptr(), argv.as_ptr(), envp.as_ptr());
                libc::_exit(127);
            }
            if !orphan {
                assert!(agent > 0, "fork");
                libc::close(pipe[0]);
                libc::close(pipe[1]);
                drop(slave);
                return agent as u32;
            }
            let bytes = agent.to_ne_bytes();
            libc::write(pipe[1], bytes.as_ptr().cast(), bytes.len());
            libc::_exit(0);
        }
        libc::close(pipe[1]);
        let mut status = 0;
        libc::waitpid(middle, &mut status, 0);
        let mut bytes = [0u8; 4];
        assert_eq!(libc::read(pipe[0], bytes.as_mut_ptr().cast(), 4), 4);
        libc::close(pipe[0]);
        drop(slave);
        let pid = i32::from_ne_bytes(bytes);
        assert!(pid > 0, "fork");
        pid as u32
    }
}

/// The world's folder, where a fixture agent logs what it takes.
const AGENT_DIR: &str = "VENDETTA_WORLD_DIR";
/// The native bridges' socket folder of the worker that runs it.
const AGENT_NATIVE: &str = "VENDETTA_WORLD_NATIVE";
/// Where it writes its status record.
const AGENT_HOOKS: &str = "VENDETTA_WORLD_HOOKS";
/// The worker's control socket it calls, when the test names one.
const AGENT_CONTROL: &str = "VENDETTA_WORLD_CONTROL";
/// Set: it is the plugin this names, which its worker supervises.
const AGENT_PLUGIN: &str = "VENDETTA_WORLD_PLUGIN";
/// Set: it is the owner at a terminal, calling the worker as told, not an agent.
const AGENT_OWNER: &str = "VENDETTA_WORLD_OWNER";
/// Its conversation, when not `fixture-PID`.
const AGENT_SESSION: &str = "VENDETTA_WORLD_SESSION";

/// Waits for the next event `kind` on `client`, up to five seconds.
/// Writes `name` in `repo` and commits it on `main`, as a pushed edit.
pub(crate) fn commit(repo: &Path, name: &str, text: &str) {
    std::fs::write(repo.join(name), text).unwrap();
    git(repo, &["add", "--", name]);
    git(
        repo,
        &["commit", "-q", "--allow-empty", "-m", "project file"],
    );
}

/// git in `folder`, with no system or user config but a name to commit as:
/// what it printed.
pub(crate) fn git(folder: &Path, args: &[&str]) -> String {
    let done = std::process::Command::new("git")
        .args([
            "-c",
            "init.defaultBranch=main",
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&done.stderr)
    );
    String::from_utf8(done.stdout).unwrap()
}

pub(crate) fn expect_event(client: &vendetta_protocol_rt::Client, kind: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!left.is_zero(), "no {kind} event");
        if let Some(event) = client.next_event(left).unwrap()
            && serde_json::to_value(&event).unwrap()["kind"] == kind
        {
            return;
        }
    }
}

/// Reads events on `client` until none came for a moment.
pub(crate) fn drain_events(client: &vendetta_protocol_rt::Client) {
    while client
        .next_event(std::time::Duration::from_millis(300))
        .unwrap()
        .is_some()
    {}
}

/// A world's scans see its test's processes, not the thousands the host runs.
fn only_own_processes() {
    #[cfg(target_os = "linux")]
    vendetta_protocol_rt::process::hide_older();
}

/// With `VENDETTA_WORLD_TRACE` set, says how long each call slower than
/// 100 ms took, or than the milliseconds it names, and each wait; and when,
/// since the test's first trace.
fn trace(what: &str, started: std::time::Instant) {
    static FIRST: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let Some(limit) = std::env::var("VENDETTA_WORLD_TRACE").ok() else {
        return;
    };
    let limit = std::time::Duration::from_millis(limit.parse().unwrap_or(100));
    let at = FIRST.get_or_init(|| started).elapsed();
    if started.elapsed() > limit {
        eprintln!(
            "world: {what} took {:?} (by {:.2} s)",
            started.elapsed(),
            at.as_secs_f64()
        );
    }
}

/// Waits up to 15 seconds for `done`: a ceiling for a loaded host, never a pace.
pub(crate) fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    let deadline = started + std::time::Duration::from_secs(15);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    trace(what, started);
}

/// A fixture agent's process, when this test binary runs as one: its native
/// bridge takes text and photos and logs them, and answers inspections idle. It ends with
/// its test, or after a minute.
pub(crate) fn agent_main() {
    use std::io::{BufRead, Write};
    let var = |name| vendetta_instance::var_os(name).map(PathBuf::from);
    let (Some(dir), Some(native), Some(hooks)) =
        (var(AGENT_DIR), var(AGENT_NATIVE), var(AGENT_HOOKS))
    else {
        return;
    };
    let pid = std::process::id();
    // A plugin its worker supervises: it only calls as the test asks.
    if let Some(name) = vendetta_instance::var_os(AGENT_PLUGIN) {
        plugin_main(&dir, name.to_str().unwrap());
    }
    // The owner at a terminal of their own: it only calls, never reports.
    if vendetta_instance::var_os(AGENT_OWNER).is_some() {
        answer_calls(&dir, pid);
        // sleep-ok: a stand-in process that stays alive until its test ends it.
        std::thread::sleep(std::time::Duration::from_secs(600));
        std::process::exit(0);
    }
    let start = vendetta_protocol_rt::process::process_start(pid);
    let log = dir.join(format!("input-{pid}.log"));
    let args = std::fs::read_to_string(dir.join(format!("args-{pid}"))).unwrap_or_default();
    let args: Vec<&str> = args.lines().collect();
    // A resume continues its conversation, named or by its transcript;
    // else a new one.
    let resumed = args
        .iter()
        .position(|arg| *arg == "--resume")
        .and_then(|at| args.get(at + 1))
        .map(|id| {
            std::fs::read_to_string(id)
                .ok()
                .and_then(|text| {
                    let header: Value = serde_json::from_str(text.lines().next()?).ok()?;
                    header["id"].as_str().map(str::to_owned)
                })
                .unwrap_or_else(|| (*id).to_owned())
        });
    let session = vendetta_instance::var(AGENT_SESSION)
        .ok()
        .or_else(|| resumed.clone())
        .unwrap_or_else(|| format!("fixture-{pid}"));
    // With `fixture-home`, a new conversation keeps a transcript there
    // (`FIXTURE_AGENT_DIR`), which a resume names.
    let home = dir.join("fixture-home/sessions/fixture");
    // With `untranscribed` too, none: as an agent before its first turn.
    if resumed.is_none() && home.is_dir() && !dir.join("untranscribed").exists() {
        let cwd = std::env::current_dir().unwrap();
        let header = json!({"type": "session", "id": session, "cwd": cwd});
        let ms = chrono::Utc::now().timestamp_millis();
        std::fs::write(
            home.join(format!("{ms}_{session}.jsonl")),
            format!("{header}\n"),
        )
        .unwrap();
    }
    let path = native.join(format!(
        "{}-{pid}-{start}.sock",
        vendetta_layers_testing::fixture::ID
    ));
    let _ = std::fs::remove_file(&path);
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let record = json!({
        "provider": vendetta_layers_testing::fixture::ID,
        "pid": pid,
        "process_start": start,
        "session_id": session,
        "state": "idle",
        "detail": "Fixture ready",
        "updated_ms": chrono::Utc::now().timestamp_millis(),
    });
    // Still starting while the test's `starting` file is there: no status yet.
    while dir.join("starting").exists() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let status = hooks.join(format!("{pid}.json"));
    std::fs::write(status.with_extension("tmp"), record.to_string()).unwrap();
    // With `ends`, a resume is over before any listing had it: one names every
    // process alive that has reported, so its report comes once it is gone.
    if resumed.is_some() && dir.join("ends").exists() {
        let mut report = std::process::Command::new("sh");
        // In a group of its own: its terminal's end hangs up the agent's.
        std::os::unix::process::CommandExt::process_group(&mut report, 0)
            .arg("-c")
            .arg("while [ -e /proc/$0 ]; do sleep 0.01; done; exec mv \"$1\" \"$2\"")
            .arg(pid.to_string())
            .args([&status.with_extension("tmp"), &status])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::process::exit(1);
    }
    std::fs::rename(status.with_extension("tmp"), &status).unwrap();
    // With `tool-SESSION`, that conversation runs a tool: its own program again, which
    // looks like an agent and never reports.
    if dir.join(format!("tool-{session}")).exists() {
        let mut tool = std::process::Command::new(std::env::args_os().next().unwrap())
            .args(std::env::args_os().skip(1))
            .env(AGENT_OWNER, "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        vendetta_instance::spawn(move || tool.wait());
    }
    // With `crash`, a resume exits once the worker records its start: a quick
    // exit, not a start that never showed.
    if resumed.is_some() && dir.join("crash").exists() {
        let mine = format!("/{}:{pid}/{}:{start}", pid.to_string().len(), start.len());
        let store = hooks.join("project-agents.json");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline
            && !std::fs::read_to_string(&store).is_ok_and(|text| text.contains(&mine))
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::process::exit(1);
    }
    answer_calls(&dir, pid);
    // It ends after a minute, or the seconds the test's `lifetime` names.
    let lifetime = std::fs::read_to_string(dir.join("lifetime"))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(60);
    vendetta_instance::spawn(move || {
        // sleep-ok: a stand-in agent's lifetime, what the test names.
        std::thread::sleep(std::time::Duration::from_secs(lifetime));
        std::process::exit(0);
    });
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let mut line = String::new();
        if std::io::BufReader::new(&stream)
            .read_line(&mut line)
            .is_err()
        {
            continue;
        }
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let mut response = json!({
            "v": 1,
            "identity": request["identity"],
            "ok": true,
            "images_supported": true,
            "text_supported": true,
        });
        match request["op"].as_str() {
            Some("inspect") => {
                response["can_submit"] = json!(true);
                let saves = std::env::var_os(vendetta_layers_testing::fixture::SAVES_MESSAGES);
                response["keeps_ids"] = json!(saves.is_some());
                response["takes_ids"] = json!(saves.is_some());
                // The rows the test says its messages are.
                if let Ok(rows) = std::fs::read_to_string(dir.join(format!("rows-{pid}"))) {
                    response["rows"] = serde_json::from_str(&rows).unwrap();
                }
                // The dialogs the test opened in it.
                if let Ok(open) = std::fs::read_to_string(dir.join(format!("approvals-{pid}"))) {
                    response["approvals"] = serde_json::from_str(&open).unwrap();
                }
                // The question the test opened in it, and its call.
                if let Ok(open) = std::fs::read_to_string(dir.join(format!("question-{pid}"))) {
                    let open: Value = serde_json::from_str(&open).unwrap();
                    response["question"] = open["question"].clone();
                    response["question_call"] = open["call"].clone();
                }
            }
            Some("answer") => {
                std::fs::remove_file(dir.join(format!("question-{pid}"))).unwrap();
                response["submitted"] = json!(true);
            }
            Some("approve") => {
                std::fs::remove_file(dir.join(format!("approvals-{pid}"))).unwrap();
                response["submitted"] = json!(true);
            }
            // What was typed there began a turn just now.
            Some("interrupt") if request["turn"].is_string() && dir.join("typed-over").exists() => {
                response["ok"] = json!(false);
                response["rejected"] = json!(true);
                response["error"] = json!("other_turn");
            }
            // The turn just ends: it holds no message that could go now.
            Some("interrupt") => {
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.join(format!("interrupts-{pid}.log")))
                    .unwrap();
                writeln!(file, "{}", request["turn"].as_str().unwrap_or("ended")).unwrap();
                response["submitted"] = json!(request["held"] != true);
            }
            // With `holds`, it holds what it took until the turn that runs is over.
            Some("withdraw") if dir.join("holds").exists() => {
                std::fs::write(
                    dir.join(format!("withdrawn-{pid}")),
                    request["prompt"].to_string(),
                )
                .unwrap();
                response["submitted"] = json!(true);
            }
            Some("withdraw") => {
                response["ok"] = json!(false);
                response["rejected"] = json!(true);
                response["error"] = json!("unavailable");
            }
            Some(op @ ("text" | "image")) => {
                if let Some(id) = request["request"].as_str() {
                    std::fs::write(dir.join(format!("last-id-{pid}")), id).unwrap();
                }
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&log)
                    .unwrap();
                writeln!(file, "{}", request["text"]).unwrap();
                // It works on a text naming the test's `busy` cue, as an
                // agent works on its brief.
                let text = request["text"].as_str().unwrap_or_default();
                if std::fs::read_to_string(dir.join("busy"))
                    .is_ok_and(|cue| !cue.is_empty() && text.contains(&cue))
                {
                    let mut working = record.clone();
                    working["state"] = json!("running");
                    working["detail"] = json!("Briefed");
                    working["updated_ms"] = json!(chrono::Utc::now().timestamp_millis());
                    std::fs::write(status.with_extension("tmp"), working.to_string()).unwrap();
                    std::fs::rename(status.with_extension("tmp"), &status).unwrap();
                }
                if op == "image" {
                    let mut photos = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(dir.join(format!("images-{pid}.log")))
                        .unwrap();
                    for image in request["images"].as_array().into_iter().flatten() {
                        writeln!(photos, "{image}").unwrap();
                    }
                }
                // With `silent`, it goes with what it took and never answers.
                if dir.join("silent").exists() {
                    continue;
                }
                response["submitted"] = json!(true);
            }
            _ => {
                response["ok"] = json!(false);
                response["error"] = json!("unsupported");
            }
        }
        let _ = stream.write_all(format!("{response}\n").as_bytes());
    }
}

/// Answers each `call-PID` file the test writes in `dir`: `{method, params}`
/// called on the worker's control socket from this process `pid`, as its
/// own CLI would; the answer in `called-PID`, `{result}` or `{error}`. One in
/// `call-PID-beside` is called at once too, whatever still waits.
fn answer_calls(dir: &Path, pid: u32) {
    let files = [pid.to_string(), format!("{pid}-beside")].map(|caller| {
        (
            dir.join(format!("call-{caller}")),
            dir.join(format!("called-{caller}")),
        )
    });
    vendetta_instance::spawn(move || {
        loop {
            for (request, answer) in &files {
                if let Ok(text) = std::fs::read_to_string(request) {
                    let _ = std::fs::remove_file(request);
                    let answer = answer.clone();
                    vendetta_instance::spawn(move || answer_call(&text, &answer));
                }
            }
            // sleep-ok: a stand-in's serving loop, which looks for a request each step.
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });
}

/// Makes the call `text` asks for and writes what came of it to `answer`.
fn answer_call(text: &str, answer: &Path) {
    let asked: Value = serde_json::from_str(text).unwrap();
    let called = vendetta_instance::var_os(AGENT_CONTROL)
        .map(PathBuf::from)
        .map_or_else(vendetta_protocol_rt::socket_path, Ok)
        .and_then(|socket| vendetta_protocol_rt::Client::connect(&socket, "fixture"))
        .and_then(|client| {
            // A connection knows the ids it listed: an `id` given as a
            // conversation key is resolved by its listing, as the CLI does.
            // A history method's: its entry, as listed here, even while
            // a closing agent of the conversation is still listed live.
            let history = asked["method"]
                .as_str()
                .is_some_and(|method| method.contains("history") || method == "resume_agent");
            // Only a call naming a handle needs the listing.
            let named = asked["params"].get("id").is_some() || asked["params"].get("ids").is_some();
            let listed = if history || !named {
                json!({})
            } else {
                client.call("list_agents", json!({}))?
            };
            let mut params = asked["params"].clone();
            if let Some(key) = params["id"]
                .as_str()
                .filter(|id| id.starts_with("vendetta:"))
                .map(str::to_owned)
                && let Some(found) = listed["agents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|agent| agent["conversation_key"] == key.as_str())
            {
                params["id"] = found["id"].clone();
            } else if let Some(key) = params["id"]
                .as_str()
                .filter(|id| id.starts_with("vendetta:"))
                .map(str::to_owned)
                && history
            {
                let history = client.call("list_history", json!({"conversation_key": key}))?;
                if let Some(found) = history["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|entry| entry["conversation_key"] == key.as_str())
                {
                    params["id"] = found["id"].clone();
                }
            }
            client.call(asked["method"].as_str().unwrap(), params)
        });
    let written = match called {
        Ok(result) => json!({"result": result}),
        Err(error) => json!({"error": format!("{error:#}")}),
    };
    let partial = answer.with_extension("tmp");
    std::fs::write(&partial, written.to_string()).unwrap();
    std::fs::rename(partial, answer).unwrap();
}

/// A scripted plugin `name`: connected to its worker's control socket, it
/// calls what each `plugin-call` file in `dir` asks, `{method, params}`, or
/// with `{"close": true}` ends its connection and opens another; the answer
/// in `plugin-called`. Ends when its supervisor closes its stdin.
fn plugin_main(dir: &Path, name: &str) -> ! {
    vendetta_instance::spawn(|| {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        std::process::exit(0);
    });
    let socket = PathBuf::from(vendetta_instance::var_os("VENDETTA_CONTROL_SOCKET").unwrap());
    let connect = || {
        let client = vendetta_protocol_rt::Client::connect(&socket, name).unwrap();
        client
            .call("report_health", json!({"state": "running"}))
            .unwrap();
        client
    };
    // With `plugin-services.json`, it serves those services: each call
    // answered with its arguments and its caller, as the plugin sees them.
    if let Ok(services) = std::fs::read_to_string(dir.join("plugin-services.json")) {
        let services: Value = serde_json::from_str(&services).unwrap();
        let serving = std::sync::Arc::new(connect());
        serving
            .call("set_services", json!({"services": services}))
            .unwrap();
        serving
            .subscribe(&[vendetta_protocol::Topic::ServiceCalls])
            .unwrap();
        vendetta_instance::spawn(move || {
            loop {
                let Ok(event) = serving.next_event(std::time::Duration::from_secs(1)) else {
                    std::process::exit(0);
                };
                if let Some(vendetta_protocol::Event::ServiceCall { call, .. }) = event {
                    let serving = serving.clone();
                    vendetta_instance::spawn(move || {
                        let taken = serving.call("service_take", json!({"call": call})).unwrap();
                        let result = json!({"args": taken["args"], "caller": taken["caller"]});
                        let _ =
                            serving.call("service_reply", json!({"call": call, "result": result}));
                    });
                }
            }
        });
    }
    let mut client = connect();
    // Beside another one in the same folder.
    let named = dir.join(name);
    let dir = if name == "scripted" { dir } else { &named };
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("plugin-ready"), "").unwrap();
    let (request, answer) = (dir.join("plugin-call"), dir.join("plugin-called"));
    loop {
        if let Ok(text) = std::fs::read_to_string(&request) {
            let _ = std::fs::remove_file(&request);
            let asked: Value = serde_json::from_str(&text).unwrap();
            let written = if asked["close"] == true {
                drop(client);
                client = connect();
                json!({"result": "closed"})
            } else {
                match client.call(asked["method"].as_str().unwrap(), asked["params"].clone()) {
                    Ok(result) => json!({"result": result}),
                    Err(error) => json!({"error": format!("{error:#}")}),
                }
            };
            let partial = answer.with_extension("tmp");
            std::fs::write(&partial, written.to_string()).unwrap();
            std::fs::rename(partial, &answer).unwrap();
        }
        // sleep-ok: a stand-in's serving loop, which looks for a request each step.
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Makes `folder`, private to this user.
fn private(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::set_permissions(folder, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
}
