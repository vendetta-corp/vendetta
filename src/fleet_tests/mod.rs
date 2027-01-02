//! A fleet in one test process: an in-process coordinator, this process's
//! own worker joined to it, and stand-in workers that link as a worker does
//! and answer the coordinator's channels from a script. In place of the
//! integration tests that ran each as a process of an itest build.
//!
//! Each is an instance of its own (`docs/dev/instances.md`), with its own
//! home and XDG folders, as on hosts of their own.

mod agents;
mod app_delete;
mod app_relay;
mod auto;
mod cards;
mod cards_linking;
mod chat_log;
mod chat_moves;
mod close_elsewhere;
mod contained;
mod contained_limits;
mod coordinator;
mod credentials;
mod declared_resume;
mod delete_elsewhere;
mod delete_turns;
mod dialogs;
mod fleet_places;
mod fleet_projects;
mod groups;
mod harness_limits;
mod held_replies;
mod holders;
mod homes;
mod host_devices;
mod hosts;
mod joined;
mod joins;
mod just_linked;
mod leases;
mod library;
mod links;
mod lists_of_others;
mod live;
mod master;
mod message_logs;
mod model_choice;
mod notes;
mod odd_answers;
mod one_call;
mod own_alone;
mod partial_history;
mod person_notes;
mod plugin_state;
mod plugins_anywhere;
mod project_files;
mod proxies;
mod reach;
mod receipts;
mod reopen_elsewhere;
mod runs;
mod same_rule;
mod schedules;
mod served;
mod starting_lists;
mod tool_detail;
mod waiting_deletions;
mod waiting_updates;
mod workers;

use crate::worker::fleet_agents::{Looks, Wake, tell, tell_lists};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_base::link::lists::LISTS;
use vendetta_base::link::{
    Link, drive,
    wire::{Line, Own},
};
use vendetta_coordinator::coordinator::{client, serve};
use vendetta_instance::Instance;
use vendetta_protocol::rpc::{
    Request,
    coordinator::{Join, Joined, LINK_PROTOCOL, LinkHello},
    groups::GroupKept,
};

/// How long a wait for something the fleet does takes at most.
pub(crate) const WAIT: Duration = Duration::from_secs(20);

/// Waits until `check` gives a value, or fails with `what`.
pub(crate) fn wait<T>(what: impl Fn() -> String, mut check: impl FnMut() -> Option<T>) -> T {
    wait_for(WAIT, what, &mut check)
}

pub(crate) fn wait_for<T>(
    within: Duration,
    what: impl Fn() -> String,
    check: &mut impl FnMut() -> Option<T>,
) -> T {
    let deadline = Instant::now() + within;
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "{}", what());
        thread::sleep(Duration::from_millis(20));
    }
}

/// Sets this test process's timers, before any thread reads them.
pub(crate) fn timers(timers: &[(&str, &str)]) {
    for (name, value) in timers {
        // SAFETY: called first in a test, before it starts a thread; nextest
        // runs each test in a process of its own.
        unsafe { std::env::set_var(format!("VENDETTA_TEST_{name}_MS"), value) };
    }
}

/// The coordinator, in this process, behind a cut-able loopback relay:
/// [`Coordinator::cut`] is the coordinator down as its workers see it.
pub(crate) struct Coordinator {
    /// Where this process's worker dials it: through the relay.
    pub url: String,
    /// Where stand-ins dial it: never cut.
    pub direct: String,
    relay: Arc<Relay>,
    /// Held from an invite until its join: the coordinator keeps one
    /// pending invite, which the next replaces.
    inviting: Mutex<()>,
    pub world: crate::world::coordinator::Coordinator,
}

impl Coordinator {
    /// Runs one, `extra` following its `[coordinator]` table.
    pub(crate) fn start(extra: &str) -> Self {
        Self::start_with(extra, &[])
    }

    /// As [`Self::start`], with `variables` in its environment.
    pub(crate) fn start_with(extra: &str, variables: &[(&str, &str)]) -> Self {
        Self::of(crate::world::coordinator::Coordinator::start_with(
            "coordinator",
            extra,
            variables,
        ))
    }

    /// `world` with a relay before it.
    pub(crate) fn of(world: crate::world::coordinator::Coordinator) -> Self {
        let direct = world.url();
        let relay = Relay::start(direct.trim_start_matches("http://").parse().unwrap());
        Self {
            url: format!("http://{}", relay.address),
            direct,
            relay,
            inviting: Mutex::new(()),
            world,
        }
    }

    /// Stops it, does `meanwhile`, and starts it on a copy of its state, `extra` its config:
    /// the workers that joined it link to that one.
    pub(crate) fn restart(
        &mut self,
        extra: &str,
        variables: &[(&str, &str)],
        meanwhile: impl FnOnce(),
    ) {
        let state = vendetta_coordinator::coordinator::state_directory;
        let from = self.world.run(state);
        self.world.stop_now().unwrap();
        self.cut();
        meanwhile();
        let again = crate::world::coordinator::Coordinator::start_on(
            "coordinator-again",
            extra,
            variables,
            |to| {
                std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                assert!(!to.exists());
                copy_state(&from, to);
            },
        );
        self.direct = again.url();
        let listens = self.direct.trim_start_matches("http://").parse().unwrap();
        *self.relay.inner.lock().unwrap() = listens;
        self.world = again;
        self.restore();
    }

    pub(crate) fn call(&self, method: &str, params: Value) -> Value {
        self.world
            .call(method, params)
            .unwrap_or_else(|error| panic!("{method}: {error:#}"))
    }

    /// A single-use code for a worker named `name`.
    pub(crate) fn invite(&self, name: &str) -> String {
        self.world.invite(name).unwrap()
    }

    /// Its workers' links end, and none links again until [`Self::restore`].
    pub(crate) fn cut(&self) {
        self.relay.cut(true);
    }

    pub(crate) fn restore(&self) {
        self.relay.cut(false);
    }

    /// The next `links` are refused as by a coordinator of link protocol 6
    /// to 7, which this one then replaces.
    pub(crate) fn older_for(&self, links: usize) {
        self.relay.older.store(links, Ordering::Release);
    }

    /// The link protocols [`Self::older_for`] refused.
    pub(crate) fn refused(&self) -> Vec<u32> {
        self.relay.refused.lock().unwrap().clone()
    }

    /// Its workers' links stay open and carry nothing, as with a frozen
    /// coordinator, until `held` is false.
    pub(crate) fn hold(&self, held: bool) {
        self.relay.held.store(held, Ordering::Release);
    }
}

/// Copies a coordinator's folder, but for the files it was still writing: links that end write
/// `workers.json` once more, each time a new file that then takes its place.
fn copy_state(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name.to_string_lossy().contains(".tmp.") {
            continue;
        }
        let (from, to) = (entry.path(), to.join(name));
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            copy_state(&from, &to);
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(std::fs::read_link(&from).unwrap(), &to).unwrap();
        } else if kind.is_file() {
            std::fs::copy(&from, &to).unwrap();
        }
    }
}

/// A loopback TCP relay to the coordinator's listener that can be cut.
struct Relay {
    address: std::net::SocketAddr,
    /// Where the coordinator listens.
    inner: Mutex<std::net::SocketAddr>,
    cut: AtomicBool,
    held: AtomicBool,
    older: AtomicUsize,
    refused: Mutex<Vec<u32>>,
    open: Mutex<Vec<TcpStream>>,
}

impl Relay {
    fn start(inner: std::net::SocketAddr) -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let relay = Arc::new(Self {
            address: listener.local_addr().unwrap(),
            inner: Mutex::new(inner),
            cut: AtomicBool::new(false),
            held: AtomicBool::new(false),
            older: AtomicUsize::new(0),
            refused: Mutex::default(),
            open: Mutex::new(Vec::new()),
        });
        let shared = relay.clone();
        thread::spawn(move || {
            for outer in listener.incoming().flatten() {
                if shared.cut.load(Ordering::Acquire) {
                    let _ = outer.shutdown(Shutdown::Both);
                    continue;
                }
                if shared.older.load(Ordering::Acquire) > 0 {
                    shared.refuse(outer);
                    shared.older.fetch_sub(1, Ordering::AcqRel);
                    continue;
                }
                let inner = *shared.inner.lock().unwrap();
                let Ok(inner) = TcpStream::connect(inner) else {
                    continue;
                };
                let _ = outer.set_nodelay(true);
                let _ = inner.set_nodelay(true);
                {
                    let mut open = shared.open.lock().unwrap();
                    open.push(outer.try_clone().unwrap());
                    open.push(inner.try_clone().unwrap());
                }
                for (mut from, mut to) in [
                    (outer.try_clone().unwrap(), inner.try_clone().unwrap()),
                    (inner, outer),
                ] {
                    let shared = shared.clone();
                    thread::spawn(move || {
                        let mut buffer = [0u8; 64 * 1024];
                        loop {
                            match from.read(&mut buffer) {
                                Ok(0) | Err(_) => break,
                                Ok(read) => {
                                    while shared.held.load(Ordering::Acquire) {
                                        thread::sleep(Duration::from_millis(5));
                                    }
                                    if to.write_all(&buffer[..read]).is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                        let _ = to.shutdown(Shutdown::Both);
                        let _ = from.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        relay
    }

    /// Answers a worker's hello as an older coordinator's `Registry::link` does.
    fn refuse(&self, outer: TcpStream) {
        outer.set_read_timeout(Some(WAIT)).unwrap();
        let mut socket = tungstenite::accept(outer).unwrap();
        let Ok(Some(Line::Other(Own::Hello(hello)))) = serve::receive(&mut socket) else {
            panic!("no hello");
        };
        let error = format!(
            "This coordinator speaks link protocol 6..=7, not {}",
            hello.protocol
        );
        self.refused.lock().unwrap().push(hello.protocol);
        serve::send(&mut socket, &Line::Other(Own::Refused { error })).unwrap();
        // Until the worker has read it and hangs up.
        let _ = serve::receive(&mut socket);
    }

    fn cut(&self, cut: bool) {
        self.cut.store(cut, Ordering::Release);
        if cut {
            for stream in self.open.lock().unwrap().drain(..) {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
    }
}

/// A worker of the test's ([`crate::world::worker::Worker`]) that joins,
/// and the tmux server it has, if any.
pub(crate) struct Worker(
    pub crate::world::worker::Worker,
    std::sync::OnceLock<crate::world::Agent>,
    Option<Tmux>,
);

/// A tmux server a test owns, its socket in a folder of its own (its
/// worker's goes first), ended when dropped or when its test ends.
pub(crate) struct Tmux {
    socket: PathBuf,
    _reaper: vendetta_layers_testing::reaper::OnExit,
    _dir: tempfile::TempDir,
}

impl Tmux {
    fn command(&self, args: &[&str]) -> std::process::Output {
        std::process::Command::new("tmux")
            .arg("-S")
            .arg(&self.socket)
            .args(args)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .output()
            .unwrap()
    }
}

impl Worker {
    pub(crate) fn start(name: &str, config: &str) -> Self {
        Self(
            crate::world::worker::Worker::start(name, config),
            std::sync::OnceLock::new(),
            None,
        )
    }

    /// Worker `name` on a tmux server of its own (session `Work`), where it
    /// launches its fixture harness's agents, with git reaching `forge`,
    /// and its config what `toml` gives for its folder.
    pub(crate) fn with_tmux(
        name: &str,
        forge: Option<&Forge>,
        toml: impl FnOnce(&std::path::Path) -> String,
    ) -> Self {
        let (dir, instance) = crate::world::worker::folders(name);
        let path = dir.path().to_path_buf();
        if let Some(forge) = forge {
            instance.set_var("GIT_CONFIG_GLOBAL", &forge.gitconfig);
            instance.set_var("GIT_CONFIG_NOSYSTEM", "1");
        }
        let folder = vendetta_layers_testing::tempdir().unwrap();
        let socket = folder.path().join("tmux.sock");
        let reaper = vendetta_layers_testing::reaper::OnExit::tmux(&socket).unwrap();
        let tmux = Tmux {
            socket,
            _reaper: reaper,
            _dir: folder,
        };
        let started = std::process::Command::new("tmux")
            .arg("-S")
            .arg(&tmux.socket)
            .args([
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-s",
                "Work",
                "sleep 900",
            ])
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .envs(FOLDERS.map(|variable| (variable, instance.var_os(variable).unwrap())))
            .status()
            .unwrap();
        assert!(started.success(), "{name}'s tmux server");
        let launcher = crate::world::worker_agents::launcher(&instance, &path, false);
        // A test may set the fixture's harness up itself, in its own last table.
        let mut config = toml(&path);
        if !config.contains("[harnesses.fixture]") {
            config.push_str("\n[harnesses.fixture]\n");
        }
        config.push_str(&format!("command = [{launcher:?}]\n"));
        let worker = crate::world::worker::Worker::start_in(
            instance,
            &path,
            Some(dir),
            &config,
            Some(&tmux.socket),
        )
        .unwrap();
        Self(worker, std::sync::OnceLock::new(), Some(tmux))
    }

    /// Restarted as a process is ([`crate::world::worker::Worker::restart`]),
    /// on its tmux server still, git reaching its forge still.
    pub(crate) fn restart(self) -> Self {
        let Self(worker, owner, tmux) = self;
        let worker = worker
            .restart(&["GIT_CONFIG_GLOBAL", "GIT_CONFIG_NOSYSTEM"])
            .unwrap();
        Self(worker, owner, tmux)
    }

    /// Just restarted, it starts for as long as `VENDETTA_TEST_WORKER_STARTING_MS`, or until
    /// [`Self::started`]: a harness of its never says what it is.
    pub(crate) fn still_starts(&self) {
        use vendetta_agents::agents::harness_plugins::{configure, undeclared};
        let its_own = || self.0.run(|| !undeclared());
        // Its own configuration, read after its socket serves, would undo this one.
        wait(
            || "it read its harnesses".into(),
            || its_own().then_some(()),
        );
        self.0.run(|| {
            let kept = vendetta_protocol_rt::state_directory().join("harnesses");
            configure(&kept, &["harness-late".to_owned()], &[]);
            crate::control::server::begin_listing();
        });
    }

    /// It waits for no harness any more: what it lists now is all it will.
    pub(crate) fn started(&self) {
        let now = Instant::now();
        (self.0).run(|| vendetta_agents::agents::harness_plugins::await_declared(now));
    }

    /// Its tmux server's socket.
    pub(crate) fn tmux_socket(&self) -> &std::path::Path {
        &self.2.as_ref().expect("a tmux server").socket
    }

    /// Runs tmux on its server: what it prints.
    pub(crate) fn tmux(&self, args: &[&str]) -> String {
        let done = self.2.as_ref().expect("a tmux server").command(args);
        assert!(
            done.status.success(),
            "tmux {args:?}: {}",
            String::from_utf8_lossy(&done.stderr)
        );
        String::from_utf8_lossy(&done.stdout).into_owned()
    }

    pub(crate) fn call(&self, method: &str, params: Value) -> Value {
        self.try_call(method, params)
            .unwrap_or_else(|error| panic!("{method}: {error:#}"))
    }

    pub(crate) fn try_call(&self, method: &str, params: Value) -> Result<Value> {
        self.0.call(method, params)
    }

    /// `method` as its owner calls it, from a terminal of their own.
    pub(crate) fn owner(&self, method: &str, params: Value) -> Value {
        self.try_owner(method, params)
            .unwrap_or_else(|error| panic!("{method}: {error:#}"))
    }

    pub(crate) fn try_owner(&self, method: &str, params: Value) -> Result<Value> {
        let owner = self.1.get_or_init(|| self.0.owner());
        self.0.as_agent(owner, method, params)
    }

    /// Trusts `folder`'s `vendetta.toml` of `hash` as the owner, waiting while
    /// another linked worker has not yet told the coordinator its project files.
    pub(crate) fn trust_project(&self, folder: &str, hash: &str) -> Value {
        let params = json!({"folder": folder, "trusted": true, "hash": hash});
        let last = std::cell::RefCell::new(String::new());
        wait(
            || format!("trust_project in {folder}: {}", last.borrow()),
            || match self.try_owner("trust_project", params.clone()) {
                Ok(answer) => Some(answer),
                Err(error) => {
                    let said = format!("{error:#}");
                    assert!(
                        said.starts_with("worker_unreachable: ")
                            && said.contains(&format!(
                                "did not answer, and may run a vendetta.toml in {folder}"
                            )),
                        "trust_project: {said}"
                    );
                    *last.borrow_mut() = said;
                    None
                }
            },
        )
    }

    /// Its state folder.
    pub(crate) fn state(&self) -> PathBuf {
        self.0.state()
    }

    /// `vendetta coordinator join` as `name`, through the relay: its id,
    /// once linked at its link's next poll.
    /// Workers joining at once take turns, each redeeming its own code.
    pub(crate) fn join(&self, coordinator: &Coordinator, name: &str) -> String {
        {
            let _inviting = coordinator.inviting.lock().unwrap();
            self.0
                .enroll(&coordinator.url, &coordinator.invite(name), Some(name), &[])
                .unwrap();
        }
        self.0.linked_to(&coordinator.world, name)
    }

    /// `coordinator_status`.
    pub(crate) fn status(&self) -> Value {
        self.call("coordinator_status", json!({}))
    }
}

/// A forge at `https://git.example.dev/`: bare repositories in a folder of
/// the test's, which a gitconfig of its own reaches for that URL.
pub(crate) struct Forge {
    dir: tempfile::TempDir,
    pub gitconfig: PathBuf,
}

impl Forge {
    pub(crate) fn new() -> Self {
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let gitconfig = dir.path().join("gitconfig");
        std::fs::write(
            &gitconfig,
            format!(
                "[url \"file://{}/forge/\"]\n\tinsteadOf = https://git.example.dev/\n\
                 [protocol \"file\"]\n\tallow = always\n[user]\n\tname = t\n\temail = t@t\n\
                 [init]\n\tdefaultBranch = main\n",
                dir.path().display()
            ),
        )
        .unwrap();
        Self { dir, gitconfig }
    }

    /// Runs git in `cwd` with the forge's gitconfig alone.
    pub(crate) fn git(&self, cwd: &std::path::Path, args: &[&str]) {
        let mut git = std::process::Command::new("git");
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                git.env_remove(name);
            }
        }
        let done = git
            .args(args)
            .current_dir(cwd)
            .env("GIT_CONFIG_GLOBAL", &self.gitconfig)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            done.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&done.stderr)
        );
    }

    /// `https://git.example.dev/{path}.git`, made with `files` in one commit.
    pub(crate) fn repo(&self, path: &str, files: &[(&str, &str)]) -> String {
        let seed = self.dir.path().join("seed").join(path);
        std::fs::create_dir_all(&seed).unwrap();
        self.git(&seed, &["init", "-q"]);
        for (name, text) in files {
            std::fs::write(seed.join(name), text).unwrap();
            self.git(&seed, &["add", name]);
        }
        self.git(&seed, &["commit", "-q", "-m", path]);
        let bare = self.dir.path().join("forge").join(format!("{path}.git"));
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        self.git(
            self.dir.path(),
            &[
                "clone",
                "-q",
                "--bare",
                seed.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        format!("https://git.example.dev/{path}.git")
    }

    /// A clone of `url` at `into`.
    pub(crate) fn clone(&self, url: &str, into: &std::path::Path) {
        self.git(
            self.dir.path(),
            &["clone", "-q", url, into.to_str().unwrap()],
        );
    }
}

/// The variables a worker's instance names its folders by.
const FOLDERS: [&str; 5] = [
    "HOME",
    "XDG_STATE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_RUNTIME_DIR",
    "XDG_DATA_HOME",
];

/// What a stand-in worker answers on a channel the coordinator opens.
pub(crate) type Answer = Arc<dyn Fn(&str, Value) -> Result<Value> + Send + Sync>;

/// Which of its own lists a stand-in tells.
#[derive(Clone, Copy, PartialEq)]
enum Tells {
    Nothing,
    Agents,
    /// Those the coordinator joins (`link::lists`) too.
    Lists,
    /// As `Lists`, and the test does not wait for them.
    ListsLater,
}

/// What a [`StandIn`] does with a channel opened to it.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Channels {
    #[default]
    Serves,
    /// It stays open and unanswered, its link up.
    Leaves,
    Ends,
}

/// A worker the test plays: joined with its own code, linked by hand,
/// its channels answered by a script.
pub(crate) struct StandIn {
    /// What its links do with channels, and how many were opened.
    pub channels: Arc<Mutex<(Channels, usize)>>,
    pub id: String,
    pub token: String,
    pub name: String,
    instance: Arc<Instance>,
    _dir: tempfile::TempDir,
}

impl StandIn {
    pub(crate) fn join(coordinator: &Coordinator, name: &str) -> Self {
        Self::join_with(coordinator, &coordinator.invite(name), name)
    }

    /// Joins with `code`, asking to be `name`.
    pub(crate) fn join_with(coordinator: &Coordinator, code: &str, name: &str) -> Self {
        let code = code.to_owned();
        let (dir, instance) = crate::world::worker::folders(name);
        let _entered = instance.enter();
        let key = |seed: u8| {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD.encode([seed; 32])
        };
        let answer = client::one_exchange(
            &coordinator.direct,
            Own::Join(Join {
                code,
                name: name.into(),
                os: "linux".into(),
                arch: "x86_64".into(),
                tags: Vec::new(),
                version: "0".into(),
                revision: None,
                build: "stand-in".into(),
                identity_pub: key(name
                    .bytes()
                    .fold(7u8, |seed, byte| seed.wrapping_mul(31).wrapping_add(byte))),
                seal_pub: key(name
                    .bytes()
                    .fold(7u8, |seed, byte| seed.wrapping_mul(31).wrapping_add(byte))
                    .wrapping_add(1)),
            }),
        )
        .unwrap();
        let Own::Joined(Joined { worker_id, token }) = answer else {
            panic!("{name} did not join: {answer:?}");
        };
        drop(_entered);
        Self {
            id: worker_id,
            token,
            name: name.into(),
            instance,
            channels: Arc::default(),
            _dir: dir,
        }
    }

    /// A link of `worker`'s own, with its enrollment, beside the one it keeps.
    pub(crate) fn of(worker: &Worker, name: &str) -> Self {
        let enrollment = worker
            .0
            .run(|| vendetta_base::enrollment::enrollment().unwrap());
        let (dir, instance) = crate::world::worker::folders(name);
        Self {
            id: enrollment.worker_id,
            token: enrollment.token,
            name: name.into(),
            instance,
            channels: Arc::default(),
            _dir: dir,
        }
    }

    /// Its hello, of `build`.
    pub(crate) fn hello(&self, build: &str) -> LinkHello {
        LinkHello {
            worker_id: self.id.clone(),
            token: self.token.clone(),
            protocol: LINK_PROTOCOL,
            version: "0".into(),
            revision: None,
            build: build.into(),
            app_url: None,
            master_harness: None,
            master_logins: None,
            plugins_state: None,
        }
    }

    /// Links it, answering the coordinator's channels with `answer`, and
    /// telling the agents its `list_agents` gives, as a worker does.
    pub(crate) fn link(&self, coordinator: &Coordinator, answer: Answer) -> Linked {
        self.link_as(coordinator, LINK_PROTOCOL, answer, Tells::Agents)
    }

    /// [`Self::link`], telling its other lists too: the coordinator has the
    /// first of each when this returns.
    pub(crate) fn link_listing(&self, coordinator: &Coordinator, answer: Answer) -> Linked {
        self.link_as(coordinator, LINK_PROTOCOL, answer, Tells::Lists)
    }

    /// [`Self::link_listing`], returning before it told any: right after the link.
    pub(crate) fn link_just_now(&self, coordinator: &Coordinator, answer: Answer) -> Linked {
        self.link_as(coordinator, LINK_PROTOCOL, answer, Tells::ListsLater)
    }

    /// [`Self::link`], its agents told only when `telling`.
    pub(crate) fn link_telling(
        &self,
        coordinator: &Coordinator,
        answer: Answer,
        telling: bool,
    ) -> Linked {
        let tells = if telling {
            Tells::Agents
        } else {
            Tells::Nothing
        };
        self.link_as(coordinator, LINK_PROTOCOL, answer, tells)
    }

    /// The welcome a hello at link protocol `protocol` gets.
    pub(crate) fn welcome(&self, coordinator: &Coordinator, protocol: u32) -> Own {
        let _entered = self.instance.enter();
        let mut socket = client::dial(&coordinator.direct, WAIT).unwrap();
        let hello = LinkHello {
            protocol,
            ..self.hello("stand-in")
        };
        serve::send(&mut socket, &Line::Other(Own::Hello(hello))).unwrap();
        client::tick(&socket, Duration::from_millis(100)).unwrap();
        client::answer(&mut socket, WAIT).unwrap()
    }

    /// [`Self::link`], by link protocol `protocol`.
    pub(crate) fn link_speaking(
        &self,
        coordinator: &Coordinator,
        protocol: u32,
        answer: Answer,
    ) -> Linked {
        let tells = match protocol >= vendetta_base::link::agents::PROTOCOL {
            true => Tells::Agents,
            false => Tells::Nothing,
        };
        self.link_as(coordinator, protocol, answer, tells)
    }

    fn link_as(
        &self,
        coordinator: &Coordinator,
        protocol: u32,
        answer: Answer,
        tells: Tells,
    ) -> Linked {
        // The coordinator tells each worker the groups it keeps as soon as it links: none of the test's.
        let answer: Answer = Arc::new(move |method, params| match method {
            GroupKept::METHOD => Ok(json!({})),
            _ => answer(method, params),
        });
        // Another worker's whole call is taken as a worker takes it.
        let answer: Answer = Arc::new(move |method, params| {
            if method != "fleet_call" {
                return answer(method, params);
            }
            use crate::worker::one_call::{arrived, taken};
            let call = arrived(true, params)?;
            let method = call.method.clone();
            answer(
                &method,
                taken(call, false, |method, params| answer(method, params))?,
            )
        });
        let _entered = self.instance.enter();
        let lists = answer.clone();
        let mut socket = client::dial(&coordinator.direct, WAIT).unwrap();
        serve::send(
            &mut socket,
            &Line::Other(Own::Hello(LinkHello {
                protocol,
                ..self.hello("stand-in")
            })),
        )
        .unwrap();
        client::tick(&socket, Duration::from_millis(100)).unwrap();
        match client::answer(&mut socket, WAIT).unwrap() {
            Own::Welcome { worker_id, .. } if worker_id == self.id => {}
            other => panic!("{} was not welcome: {other:?}", self.name),
        }
        serve::prepare(client::tcp(&socket).unwrap()).unwrap();
        let pool = |name| {
            vendetta_base::park::Pool::new(
                name,
                Duration::from_secs(1),
                0,
                4,
                Duration::from_millis(2),
                usize::MAX,
                false,
            )
        };
        let calls = vendetta_base::link::Calls::start(
            "stand-in calls",
            pool("stand-in read"),
            pool("stand-in call"),
        )
        .unwrap();
        let accept = Box::new({
            let (calls, channels) = (calls.clone(), self.channels.clone());
            let left = Mutex::new(Vec::new());
            move || {
                let (near, far) = std::os::unix::net::UnixStream::pair()?;
                let mut channels = channels.lock().unwrap();
                channels.1 += 1;
                match channels.0 {
                    Channels::Serves => calls.serve(far, answer.clone())?,
                    Channels::Leaves => left.lock().unwrap().push(far),
                    Channels::Ends => drop(far),
                }
                Ok(near)
            }
        });
        let events: Arc<Mutex<Vec<vendetta_protocol::Event>>> = Arc::default();
        let told = events.clone();
        let on_event = Box::new(move |event| told.lock().unwrap().push(event));
        let (link, lines) = Link::new(vendetta_link::Side::Dialer, accept, on_event);
        let heard = Arc::new((Mutex::new(Vec::<Own>::new()), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (wake, woken) = Wake::new();
        let serves: Arc<Mutex<Option<Serves>>> = Arc::default();
        let looked = Arc::new(AtomicUsize::new(0));
        let looks = Arc::<Looks>::default();
        let listed = Arc::new(AtomicUsize::new(0));
        if matches!(tells, Tells::Lists | Tells::ListsLater) {
            let (link, looks, lists) = (link.clone(), looks.clone(), lists.clone());
            let listed = listed.clone();
            vendetta_instance::Builder::new()
                .name("stand-in lists".into())
                .spawn(move || {
                    tell_lists(&link, &looks, &mut |method, asked| {
                        // Another look follows the last list's, once that is sent.
                        if listed.fetch_add(1, Ordering::SeqCst) + 1 == LISTS.len() {
                            looks.again("live");
                        }
                        lists(method, asked)
                    })
                })
                .unwrap();
        }
        if tells != Tells::Nothing {
            let (link, looked) = (link.clone(), looked.clone());
            vendetta_instance::Builder::new()
                .name("stand-in agents".into())
                .spawn(move || {
                    tell(&link, &woken, &mut || {
                        looked.fetch_add(1, Ordering::SeqCst);
                        lists("list_agents", json!({}))
                    })
                })
                .unwrap();
        }
        {
            let (link, heard, stop) = (link.clone(), heard.clone(), stop.clone());
            let (wake, looks) = (wake.clone(), looks.clone());
            let (pipes, serves) = (link.clone(), serves.clone());
            vendetta_instance::Builder::new()
                .name("stand-in link".into())
                .spawn(move || {
                    let fd = std::os::fd::AsRawFd::as_raw_fd(client::tcp(&socket).unwrap());
                    let _ = drive(
                        &mut socket,
                        fd,
                        Duration::from_millis(20),
                        &link,
                        &lines,
                        |own| {
                            if matches!(own, Own::AgentsAgain {}) {
                                wake.whole();
                            }
                            if let Own::ListAgain { list } = &own {
                                looks.again(list);
                            }
                            // Joined on the link's thread, as a worker does: what
                            // the peer sends next is for a pipe that is there.
                            if let (
                                Own::Connect {
                                    s,
                                    target,
                                    socket,
                                    id,
                                },
                                Some(serves),
                            ) = (&own, &*serves.lock().unwrap())
                            {
                                let path = serves(target, socket);
                                pipes.join_pipe_resumable(*s, id.clone(), target, socket, path);
                            }
                            heard.0.lock().unwrap().push(own);
                            heard.1.notify_all();
                            Ok(())
                        },
                        || Ok(!stop.load(Ordering::Acquire)),
                    );
                    looks.end();
                    let _ = socket.close(None);
                    let _ = socket.flush();
                })
                .unwrap();
        }
        let linked = Linked {
            link,
            events,
            heard,
            stop,
            calls,
            wake,
            looked,
            looks,
            serves,
            instance: self.instance.clone(),
        };
        if tells == Tells::Lists {
            wait(
                || "its lists are not told".into(),
                || (listed.load(Ordering::SeqCst) > LISTS.len()).then_some(()),
            );
        }
        // Welcomed before the coordinator routes to it: answered, it does. What
        // it told before is taken by then.
        linked.call("list_workers", json!({})).unwrap();
        linked
    }
}

/// A stand-in that holds both proxies' grants, as a computer that serves
/// them: its targets are none of its own, the coordinator is told its git
/// `hosts`, and each pipe the coordinator opens to it is joined to what
/// `serves` gives for the target and socket, or refused. A test of it sets a
/// short `LEASE_TTL`, as nothing is granted for one after a start.
pub(crate) struct Holder {
    pub standin: StandIn,
    pub linked: Arc<Linked>,
    pub claude: u64,
    pub git: u64,
}

pub(crate) type Serves = Arc<dyn Fn(&str, &str) -> Option<PathBuf> + Send + Sync>;

pub(crate) fn holder(
    coordinator: &Coordinator,
    name: &str,
    hosts: &[&str],
    serves: Serves,
) -> Holder {
    let standin = StandIn::join(coordinator, name);
    let linked = Arc::new(standin.link(
        coordinator,
        Arc::new(|method, _| {
            Ok(match method {
                "proxy_call" => json!({"targets": []}),
                _ => json!({}),
            })
        }),
    ));
    linked.serve_pipes(serves);
    let jobs = ["shared-logins", "git-proxy"];
    let wants = json!({"held": [], "wants": jobs.map(|job| json!({"job": job}))});
    let [claude, git] = wait(
        || format!("{name} was not granted the proxies"),
        || {
            let said = linked.call("leases_sync", wants.clone()).ok()?;
            let epoch = |job: &str| {
                let granted = said["jobs"].as_array()?.iter().find(|one| {
                    one["lease"]["job"] == job && one["lease"]["holder"] == standin.id.as_str()
                })?;
                granted["lease"]["epoch"].as_u64()
            };
            Some([epoch(jobs[0])?, epoch(jobs[1])?])
        },
    );
    // Renewed as a worker does, until its link ends.
    let renews = linked.clone();
    let held = json!({"wants": [], "held": [{"job": jobs[0], "epoch": claude}, {"job": jobs[1], "epoch": git}]});
    vendetta_instance::Builder::new()
        .name("stand-in grants".into())
        .spawn(move || {
            while renews.call("leases_sync", held.clone()).is_ok() {
                std::thread::sleep(vendetta_coordinator::coordinator::leases::sync_every()); // sleep-ok: renews as a worker does
            }
        })
        .unwrap();
    let params = json!({"method": "git_targets", "epoch": git, "hosts": hosts});
    linked.call("fleet_proxy", params).unwrap();
    Holder {
        standin,
        linked,
        claude,
        git,
    }
}

impl Linked {
    /// Joins each pipe the coordinator opens from now on, as `serves` says.
    fn serve_pipes(&self, serves: Serves) {
        *self.serves.lock().unwrap() = Some(serves);
    }
}

/// A stand-in's live link.
pub(crate) struct Linked {
    serves: Arc<Mutex<Option<Serves>>>,
    pub link: Arc<Link>,
    /// The fleet's events it was told.
    pub events: Arc<Mutex<Vec<vendetta_protocol::Event>>>,
    instance: Arc<Instance>,
    heard: Arc<(Mutex<Vec<Own>>, Condvar)>,
    stop: Arc<AtomicBool>,
    calls: Arc<vendetta_base::link::Calls>,
    wake: Wake,
    /// How often its agents were looked at to tell them.
    looked: Arc<AtomicUsize>,
    looks: Arc<Looks>,
}

impl Linked {
    /// `event` of its own: the lists it may have changed are looked at.
    pub(crate) fn happened(&self, event: vendetta_protocol::Event) {
        self.looks.happened(&event);
    }

    /// Its agents changed: it tells them, and the coordinator has heard it.
    pub(crate) fn tells(&self) {
        // The first look's line is sent once the second begins.
        for _ in 0..2 {
            let before = self.looked.load(Ordering::SeqCst);
            self.wake.look();
            wait(
                || "its agents are not looked at".into(),
                || (self.looked.load(Ordering::SeqCst) != before).then_some(()),
            );
        }
        // Answered after the lines before it.
        let _ = self.call(
            "fleet_list",
            json!({"method": "list_sandboxes", "params": {}}),
        );
    }

    /// A call on a channel of its own, as a worker's lease calls are.
    pub(crate) fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.instance
            .run(|| self.link.lease()?.call(method, params, WAIT))
    }

    /// The last line it heard for which `pick` gives a value, waiting for one.
    pub(crate) fn heard<T>(&self, pick: impl Fn(&Own) -> Option<T>) -> T {
        let deadline = Instant::now() + WAIT;
        let mut heard = self.heard.0.lock().unwrap();
        loop {
            if let Some(found) = heard.iter().rev().find_map(&pick) {
                return found;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "The stand-in heard nothing that matched");
            heard = self.heard.1.wait_timeout(heard, left).unwrap().0;
        }
    }

    pub(crate) fn close(&self) {
        self.stop.store(true, Ordering::Release);
        self.instance.run(|| self.link.close());
        self.calls.close();
    }
}

impl Drop for Linked {
    fn drop(&mut self) {
        self.close();
    }
}

/// A stand-in's answer to every channel: refused.
pub(crate) fn refuse_all() -> Answer {
    Arc::new(|method, _| bail!("The stand-in serves no {method}"))
}

/// A stand-in that takes every chat that is to go there.
pub(crate) fn takes_chats() -> Answer {
    Arc::new(|method, _| match method {
        "chat_takes" => Ok(json!({"takes": true})),
        _ => bail!("The stand-in serves no {method}"),
    })
}

/// Whether `pid` runs.
pub(crate) fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 checks only.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// The last pid a scripted plugin wrote to `path`, while it runs.
pub(crate) fn running(path: &std::path::Path) -> Option<i32> {
    let text = std::fs::read_to_string(path).ok()?;
    let pid: i32 = text.split_whitespace().last()?.parse().ok()?;
    alive(pid).then_some(pid)
}
