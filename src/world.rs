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
mod tests;

/// A fixture agent: a real process named as the fixture harness detects it.
pub(crate) struct Agent {
    _terminal: std::os::fd::OwnedFd,
    pub(crate) pid: u32,
    pub(crate) start: String,
    pub(crate) cwd: PathBuf,
    pub(crate) session: String,
    log: PathBuf,
}

impl Agent {
    /// Ends it, if it still runs the process it started as.
    pub(crate) fn kill(&self) {
        if vendetta_protocol::process::process_start(self.pid) == self.start {
            // SAFETY: a signal to the exact process this agent started.
            unsafe { libc::kill(self.pid as i32, libc::SIGKILL) };
        }
    }

    /// The texts its bridge took, in order.
    pub(crate) fn received(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    pub(crate) fn alive(&self) -> bool {
        vendetta_protocol::process::process_start(self.pid) == self.start
            && vendetta_protocol::process::info(self.pid)
                .is_some_and(|(_, name)| name == vendetta_layers_testing::fixture::ID)
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        self.kill();
    }
}

pub(crate) struct World {
    pub(crate) dir: tempfile::TempDir,
    owner: std::cell::RefCell<Option<Control>>,
    agents: std::cell::RefCell<std::collections::HashMap<u32, Control>>,
    terminals: Arc<vendetta_agents::terminals::terminal::Terminals>,
    bin: PathBuf,
}

impl World {
    pub(crate) fn new() -> Self {
        vendetta_layers_testing::serve();
        crate::control::methods::install_handles();
        vendetta_projects::above::install();
        private(&vendetta_protocol::state_directory());
        let dir = crate::test_support::tempdir().unwrap();
        let terminals =
            vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::os::unix::fs::symlink(
            std::env::current_exe().unwrap(),
            bin.join(vendetta_layers_testing::fixture::ID),
        )
        .unwrap();
        Self {
            dir,
            owner: Default::default(),
            agents: Default::default(),
            terminals,
            bin,
        }
    }

    /// The worker's state folder.
    pub(crate) fn state(&self) -> PathBuf {
        vendetta_protocol::state_directory()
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
        std::fs::write(&path, toml).unwrap();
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
        vendetta_agents::agents::relay::configure(&config.teams);
        vendetta_projects::workflows::configure(&config.workflows);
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
        owner
            .get_or_insert_with(|| Control::new(self.terminals.clone()).owner(Owner::Always))
            .call(method, arguments)
    }

    /// `agent` calls `method`, on a connection of its own.
    pub(crate) fn call_as(
        &self,
        agent: &Agent,
        method: &str,
        arguments: Value,
    ) -> anyhow::Result<Value> {
        let mut agents = self.agents.borrow_mut();
        agents
            .entry(agent.pid)
            .or_insert_with(|| {
                Control::new(self.terminals.clone())
                    .owner(Owner::Gate(Arc::new(Gate::new(agent.pid))))
                    .peer(agent.pid)
            })
            .call(method, arguments)
    }

    /// A fixture agent running in `cwd` with conversation `session`, idle.
    pub(crate) fn spawn(&self, cwd: &Path, session: &str) -> Agent {
        let state = PathBuf::from(vendetta_protocol::dirs::var_os("XDG_STATE_HOME").unwrap());
        // A terminal of its own, as an agent outside tmux has.
        let (mut master, mut slave) = (0, 0);
        // SAFETY: openpty writes the two descriptors it opens.
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        assert_eq!(opened, 0, "openpty");
        // SAFETY: both were just opened and are owned here alone.
        let (master, slave) = unsafe {
            (
                std::os::fd::OwnedFd::from_raw_fd(master),
                std::os::fd::OwnedFd::from_raw_fd(slave),
            )
        };
        let log = self.dir.path().join(format!("{session}.log"));
        let native = vendetta_agents::agents::interactive::directory().unwrap();
        private(&native);
        let pid = detached(
            &self.bin.join(vendetta_layers_testing::fixture::ID),
            cwd,
            &[
                ("XDG_STATE_HOME", state.as_os_str()),
                (AGENT_LOG, log.as_os_str()),
                (AGENT_NATIVE, native.as_os_str()),
            ],
            slave,
        );
        let start = vendetta_protocol::process::process_start(pid);
        let agent = Agent {
            _terminal: master,
            pid,
            start,
            cwd: cwd.to_path_buf(),
            session: session.into(),
            log,
        };
        let socket = native.join(format!(
            "{}-{}-{}.sock",
            vendetta_layers_testing::fixture::ID,
            agent.pid,
            agent.start
        ));
        wait("the agent's bridge", || socket.exists());
        self.status(&agent, "idle");
        agent
    }

    /// Writes `agent`'s status record.
    pub(crate) fn status(&self, agent: &Agent, state: &str) {
        let directory = vendetta_agents::agents::hooks::directory();
        private(&directory);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let record = json!({
            "provider": vendetta_layers_testing::fixture::ID,
            "pid": agent.pid,
            "process_start": agent.start,
            "session_id": agent.session,
            "state": state,
            "detail": "",
            "updated_ms": now,
        });
        let path = directory.join(format!("{}.json", agent.pid));
        let partial = path.with_extension("tmp");
        std::fs::write(&partial, record.to_string()).unwrap();
        std::fs::rename(partial, path).unwrap();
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

fn which(name: &str) -> PathBuf {
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .map(|folder| folder.join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("no {name} on PATH"))
}

/// Starts `program` in `cwd` on terminal `slave`, in a session of its own,
/// orphaned at once as an agent a person started elsewhere is: no ancestor
/// of this test (a tmux pane it may run in) is its. Its pid.
fn detached(program: &Path, cwd: &Path, set: &[(&str, &std::ffi::OsStr)], slave: OwnedFd) -> u32 {
    use std::ffi::CString;
    let c = |bytes: &[u8]| CString::new(bytes).unwrap();
    let path = c(program.as_os_str().as_bytes());
    let argv = [
        path.clone(),
        c(b"--exact"),
        c(b"world::tests::fixture_agent"),
        c(b"--nocapture"),
    ];
    let argv: Vec<*const libc::c_char> = argv
        .iter()
        .map(|arg| arg.as_ptr())
        .chain([std::ptr::null()])
        .collect();
    let mut environment: Vec<CString> = std::env::vars_os()
        .filter(|(name, _)| {
            !matches!(name.to_str(), Some("TMUX" | "TMUX_PANE"))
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
    // SAFETY: pipe writes the two descriptors.
    assert_eq!(
        unsafe { libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC) },
        0
    );
    // SAFETY: between fork and exec or _exit, each child calls only
    // async-signal-safe functions on memory prepared above.
    unsafe {
        let middle = libc::fork();
        assert!(middle >= 0, "fork");
        if middle == 0 {
            let agent = libc::fork();
            if agent == 0 {
                libc::setsid();
                libc::dup2(tty, 0);
                libc::dup2(tty, 1);
                libc::dup2(tty, 2);
                libc::ioctl(0, libc::TIOCSCTTY, 0);
                libc::chdir(cwd.as_ptr());
                libc::execve(path.as_ptr(), argv.as_ptr(), envp.as_ptr());
                libc::_exit(127);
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

/// Where a fixture agent logs each text its bridge takes, one JSON string a line.
const AGENT_LOG: &str = "VENDETTA_WORLD_AGENT_LOG";
/// The native bridges' socket folder of the worker that runs it.
const AGENT_NATIVE: &str = "VENDETTA_WORLD_AGENT_NATIVE";

/// Waits up to five seconds for `done`.
pub(crate) fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// A fixture agent's process, when this test binary runs as one: its native
/// bridge takes text and logs it, and answers inspections idle. It ends with
/// its test, or after a minute.
pub(crate) fn agent_main() {
    use std::io::{BufRead, Write};
    let (Some(log), Some(native)) = (std::env::var_os(AGENT_LOG), std::env::var_os(AGENT_NATIVE))
    else {
        return;
    };
    let pid = std::process::id();
    let start = vendetta_protocol::process::process_start(pid);
    let path = PathBuf::from(native).join(format!(
        "{}-{pid}-{start}.sock",
        vendetta_layers_testing::fixture::ID
    ));
    let _ = std::fs::remove_file(&path);
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(60));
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
            "images_supported": false,
            "text_supported": true,
        });
        match request["op"].as_str() {
            Some("inspect") => {}
            Some("text") => {
                let mut file = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&log)
                    .unwrap();
                writeln!(file, "{}", request["text"]).unwrap();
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

/// Makes `folder`, private to this user.
fn private(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::set_permissions(folder, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
}
