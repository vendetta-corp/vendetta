//! Sandboxes in the test process (`docs/dev/instances.md`): runtime
//! `world`, an in-process provisioner whose container is a [`Worker`] of
//! its own, started in the sandbox's environment, and whose reporter runs on
//! a thread of that worker's instance over a socket pair.
//!
//! What a container's mounts would do is done with paths: the clone and
//! inbox are bound at their own path, so they are the same folders here; the
//! image's home (`/home/agent`) is the container's own folder, its volumes
//! moved in where the spec mounts them while it exists (no symlinks: native
//! sockets refuse a folder through one). The image is nothing: building one
//! records its tag, and a throwaway run or exec runs on this host in the
//! container's folders. What only a runtime has (other mounts, limits,
//! users, tmux in the image) is not modelled.

use super::worker::Worker;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use vendetta_instance::Instance;
use vendetta_provision::{
    Argv, Call, Container, Description, Endpoint, ImageEntry, ImageInfo, ImageUser, Ran, Request,
    Spec, Status, VolumeInfo,
};

/// The runtime's name in `[sandboxes] runtime`.
pub(crate) const RUNTIME: &str = "world";
/// The tmux server inside, as the image's entrypoint names it.
const TMUX: &str = "vendetta";
/// The image's home, where the spec mounts volumes.
const HOME: &str = "/home/agent";

pub(crate) struct Boxes {
    root: tempfile::TempDir,
    state: Mutex<State>,
    cuts: Arc<Mutex<Vec<Cut>>>,
    /// The containers whose reporters take until told otherwise to start.
    slow: Mutex<std::collections::BTreeSet<String>>,
}

/// When a container's link is cut, by the next request of a method on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum At {
    /// Before it reaches the sandbox.
    Request,
    /// Once it ran, before its answer reaches the host.
    Answer,
    /// Before it reaches the sandbox, and no link comes back until
    /// [`Boxes::relink`].
    Good,
}

struct Cut {
    container: String,
    method: &'static str,
    at: At,
    /// The request whose answer is waited for: its channel and id. Of one cut
    /// for good, that it was.
    asked: Option<(u64, u64)>,
}

#[derive(Default)]
struct State {
    /// Tag to id.
    images: BTreeMap<String, String>,
    /// Volume to its labels.
    volumes: BTreeMap<String, BTreeMap<String, String>>,
    containers: BTreeMap<String, Made>,
}

struct Made {
    spec: Spec,
    /// The id of the image it runs.
    image: String,
    /// The environment every process in it has: set, or unset (`None`).
    env: Vec<(String, Option<std::ffi::OsString>)>,
    running: Option<Running>,
}

/// A started container's processes, each an instance of its own as each
/// is a process of its own there.
struct Running {
    worker: Arc<Worker>,
    /// Its scheduler, beside its worker as the entrypoint runs it.
    scheduler: Arc<Instance>,
    scheduling: Option<std::thread::JoinHandle<Result<()>>>,
    /// Whether its scheduler waits to start (`VENDETTA_TEST_WORLD_SCHEDULER_HELD`).
    held: Arc<Held>,
    /// Its tmux server's socket.
    tmux: PathBuf,
    /// Its tmux server, which ends when this does.
    _server: TmuxServer,
    /// Its reporters, which end with it as their processes would.
    reporters: Vec<Reporter>,
    /// Paused: the runtime says it is busy, and its reporters are frozen.
    paused: bool,
}

impl Made {
    /// A new process in it: an instance with its environment.
    fn process(&self, name: &str) -> Arc<Instance> {
        let instance = Instance::new(format!("{name} in {}", self.spec.name));
        instance.set_time_scale(super::TIME_SCALE);
        for (variable, value) in &self.env {
            match value {
                Some(value) => instance.set_var(variable, value),
                None => instance.remove_var(variable),
            }
        }
        instance
    }
}

/// The containers' and volumes' folder, and its boxes, stopped as the process exits.
static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
static BOXES_AT_EXIT: std::sync::OnceLock<Arc<Boxes>> = std::sync::OnceLock::new();

impl Boxes {
    /// Makes runtime [`RUNTIME`] this process's, once; each call gives the same.
    pub(crate) fn install() -> Arc<Self> {
        static BOXES: std::sync::OnceLock<Arc<Boxes>> = std::sync::OnceLock::new();
        BOXES
            .get_or_init(|| {
                let boxes = Arc::new(Self {
                    root: vendetta_layers_testing::tempdir().unwrap(),
                    state: Mutex::default(),
                    cuts: Arc::default(),
                    slow: Mutex::default(),
                });
                vendetta_provision::install(RUNTIME, boxes.clone());
                // A static never drops: its containers stop and its folder
                // goes as the process exits.
                let _ = BOXES_AT_EXIT.set(boxes.clone());
                ROOT.set(boxes.root.path().to_path_buf()).unwrap();
                extern "C" fn remove_root() {
                    if let Some(boxes) = BOXES_AT_EXIT.get()
                        && let Ok(mut state) = boxes.state.try_lock()
                    {
                        for made in state.containers.values_mut() {
                            drop(made.running.take());
                        }
                    }
                    if let Some(root) = ROOT.get() {
                        let _ = std::fs::remove_dir_all(root);
                    }
                }
                // SAFETY: registers a function that stops boxes and removes a folder.
                unsafe { libc::atexit(remove_root) };
                boxes
            })
            .clone()
    }

    /// Its state, also after a test's panic held it: a drop still stops
    /// its containers.
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn volume(&self, name: &str) -> PathBuf {
        self.root.path().join("v").join(name)
    }

    fn folder(&self, container: &str) -> PathBuf {
        self.root.path().join("c").join(container)
    }

    /// Container `name`'s worker, while it runs.
    pub(crate) fn worker(&self, name: &str) -> Option<Arc<Worker>> {
        self.state
            .lock()
            .unwrap()
            .containers
            .get(name)
            .and_then(|made| made.running.as_ref())
            .map(|running| running.worker.clone())
    }

    /// Makes container `spec` and starts it, as a runtime's `run` does.
    fn create(&self, spec: Spec) -> Result<()> {
        let name = spec.name.clone();
        self.make(spec)?;
        self.start(&name)
    }

    fn make(&self, spec: Spec) -> Result<()> {
        let image = self
            .image(&spec.image)
            .with_context(|| format!("{}: no such image", spec.image))?;
        let mut state = self.state();
        ensure!(
            !state.containers.contains_key(&spec.name),
            "the container name {} is already in use",
            spec.name
        );
        let folder = self.folder(&spec.name);
        let home = folder.join("home");
        for path in [&home, &folder.join("runtime"), &folder.join("tmux")] {
            std::fs::create_dir_all(path)?;
            super::private(path);
        }
        for volume in &spec.volumes {
            ensure!(
                state.volumes.contains_key(&volume.volume),
                "no such volume: {}",
                volume.volume
            );
            let at = self.inside(&spec.name, Path::new(&volume.path));
            std::fs::create_dir_all(at.parent().unwrap())?;
            std::fs::rename(self.volume(&volume.volume), &at)?;
        }
        let mut env: Vec<(String, Option<std::ffi::OsString>)> = spec
            .env
            .iter()
            .map(|(name, value)| (name.clone(), Some(value.into())))
            .collect();
        for (name, value) in [
            ("HOME", home.clone()),
            ("XDG_STATE_HOME", home.join(".local/state")),
            ("XDG_DATA_HOME", home.join(".local/share")),
            ("XDG_CONFIG_HOME", home.join(".config")),
            ("XDG_RUNTIME_DIR", folder.join("runtime")),
            ("TMUX_TMPDIR", folder.join("tmux")),
            ("CLAUDE_CONFIG_DIR", home.join(".claude")),
            // The fixture harness's transcripts, in the state volume.
            (
                "FIXTURE_AGENT_DIR",
                home.join(".local/state/world/fixture-home"),
            ),
        ] {
            env.push((name.into(), Some(value.into())));
        }
        for name in ["TMUX", "TMUX_PANE", "VENDETTA_CONFIG"] {
            env.push((name.into(), None));
        }
        // The host's test settings, as the fake provisioner passes them on.
        for (name, value) in vendetta_instance::vars() {
            if name.starts_with("VENDETTA_TEST_") && !env.iter().any(|(set, _)| *set == name) {
                env.push((name, Some(value.into())));
            }
        }
        state.containers.insert(
            spec.name.clone(),
            Made {
                spec,
                image,
                env,
                running: None,
            },
        );
        Ok(())
    }

    /// `path` inside container `name`, as a path here: the image's home is
    /// the container's own folder; any other path is this host's.
    fn inside(&self, name: &str, path: &Path) -> PathBuf {
        match path.strip_prefix(HOME) {
            Ok(rest) => self.folder(name).join("home").join(rest),
            Err(_) => path.to_path_buf(),
        }
    }

    fn start(&self, name: &str) -> Result<()> {
        let (instance, scheduler) = {
            let state = self.state();
            let made = state
                .containers
                .get(name)
                .with_context(|| format!("no such container: {name}"))?;
            if made.running.is_some() {
                return Ok(());
            }
            (made.process("worker"), made.process("scheduler"))
        };
        // What the image's entrypoint does: its folders, its tmux session in
        // the clone, and the harness its agents run (the fixture's, whose
        // folder and transcripts are in the state volume).
        let home = self.inside(name, Path::new(HOME));
        for folder in [".config/vendetta", ".local/share/projects"] {
            std::fs::create_dir_all(home.join(folder))?;
        }
        let env = |name: &str| {
            instance
                .var_os(name)
                .with_context(|| format!("{name} is not set"))
        };
        let (sandbox, clone) = (
            env(vendetta_protocol::SANDBOX_ENV)?,
            env("VENDETTA_PROJECT_DIR")?,
        );
        let agents = home.join(".local/state/world");
        std::fs::create_dir_all(agents.join("fixture-home/sessions/fixture"))?;
        let launcher = instance.run(|| {
            super::private(&vendetta_protocol_rt::state_directory());
            super::private(&vendetta_agents::agents::interactive::directory()?);
            anyhow::Ok(super::fixture_launcher(&agents))
        })?;
        let tmux_dir = self
            .folder(name)
            .join("tmux")
            .join(format!("tmux-{}", vendetta_protocol_rt::process::uid()));
        super::private(&tmux_dir);
        let socket = tmux_dir.join(TMUX);
        // Guard first: any failure from here on kills its tmux server.
        let server = TmuxServer::start(&instance, &socket)?;
        let mut tmux = instance.run(tmux_command);
        tmux.arg("-S")
            .arg(&socket)
            .args(["new-session", "-d", "-s"])
            .arg(&sandbox)
            .args(["-x", "160", "-y", "44", "-c"])
            .arg(&clone);
        let ran = vendetta_provision::bounded(tmux, std::time::Duration::from_secs(10))?;
        ensure!(ran.success(), "{name}'s tmux: {}", ran.stderr.trim());
        // Its config, where its own commands read it too.
        let config = home.join(".config/vendetta/config.toml");
        let _ = std::fs::remove_file(&config);
        std::os::unix::fs::symlink(self.folder(name).join("config.toml"), &config)?;
        // Its agents live as long as it runs.
        if !agents.join("lifetime").exists() {
            std::fs::write(agents.join("lifetime"), "600")?;
        }
        let toml = format!(
            "[harnesses]\ndefault = \"fixture\"\n[harnesses.fixture]\ncommand = [{launcher:?}]\n"
        );
        let worker = Worker::start_in(instance, &self.folder(name), None, &toml, Some(&socket))
            .with_context(|| format!("starting {name}'s worker"))?;
        // Held back until its first stop, as one starved under load is.
        let held = Arc::new(Held::new(
            scheduler
                .var_os("VENDETTA_TEST_WORLD_SCHEDULER_HELD")
                .is_some(),
        ));
        let scheduling = {
            let socket = socket.clone();
            let held = held.clone();
            scheduler.run(|| {
                vendetta_instance::Builder::new()
                    .name(format!("scheduler {name}"))
                    .spawn(move || {
                        held.wait();
                        crate::configure(None)?;
                        vendetta_scheduler::serve(
                            &vendetta_projects::scheduling::Worker,
                            &socket,
                            None,
                        )
                    })
            })?
        };
        if let Some(made) = self.state().containers.get_mut(name) {
            made.running = Some(Running {
                worker: Arc::new(worker),
                scheduler,
                scheduling: Some(scheduling),
                held,
                tmux: socket,
                _server: server,
                reporters: Vec::new(),
                paused: false,
            });
        }
        Ok(())
    }

    fn stop(&self, name: &str) -> Result<()> {
        let running = {
            let mut state = self.state();
            let made = state
                .containers
                .get_mut(name)
                .with_context(|| format!("no such container: {name}"))?;
            made.running.take()
        };
        let Some(mut running) = running else {
            return Ok(());
        };
        for reporter in running.reporters.drain(..) {
            reporter.end();
        }
        if let Some(scheduling) = running.scheduling.take() {
            stop_scheduler(name, &running, &scheduling)?;
            scheduling
                .join()
                .map_err(|_| anyhow::anyhow!("{name}'s scheduler panicked"))??;
        }
        running.worker.stop_now()?;
        super::worker::end(&running.worker.instance);
        super::worker::end(&running.scheduler);
        // Everything else in it ends with it: its tmux server and agents
        // (also when a step above failed, as `running` drops).
        drop(running);
        Ok(())
    }

    fn remove(&self, name: &str, force: bool) -> Result<()> {
        let running = {
            let state = self.state();
            let made = state
                .containers
                .get(name)
                .with_context(|| format!("no such container: {name}"))?;
            made.running.is_some()
        };
        ensure!(!running || force, "{name} runs: stop it first");
        self.stop(name)?;
        let made = self.state().containers.remove(name);
        // Its volumes go back where they are kept.
        for volume in made.iter().flat_map(|made| &made.spec.volumes) {
            let at = self.inside(name, Path::new(&volume.path));
            std::fs::rename(&at, self.volume(&volume.volume))?;
        }
        let _ = std::fs::remove_dir_all(self.folder(name));
        Ok(())
    }

    fn status(&self, name: &str) -> Option<Container> {
        let state = self.state();
        let made = state.containers.get(name)?;
        Some(Container {
            status: match &made.running {
                Some(running) if running.paused => Status::Busy,
                Some(_) => Status::Running,
                None => Status::Stopped,
            },
            image: made.image.clone(),
            labels: made.spec.labels.iter().cloned().collect(),
            lost: false,
        })
    }

    /// `command` run in container `name`'s environment, or a throwaway
    /// one's, in `workdir`, its paths under the image's home made this host's.
    fn exec(&self, name: Option<&str>, workdir: Option<&Path>, command: &[String]) -> Result<Ran> {
        let (program, arguments) = command.split_first().context("An empty command")?;
        if program == "vendetta"
            || program == vendetta_people::people::sandboxes::provisioner::VENDETTA
        {
            return self.vendetta(name, command);
        }
        let instance = match name {
            Some(name) => self.process(name, program)?,
            None => Instance::new("throwaway"),
        };
        let map = |text: &str| match name {
            Some(name) => text.replace(
                HOME,
                &self.inside(name, Path::new(HOME)).display().to_string(),
            ),
            None => text.to_owned(),
        };
        let mut process = instance.run(|| vendetta_instance::command(map(program)));
        process.args(arguments.iter().map(|argument| map(argument)));
        if let Some(workdir) = workdir {
            process.current_dir(map(&workdir.display().to_string()));
        }
        vendetta_provision::bounded(process, std::time::Duration::from_secs(60))
    }

    /// A new process in running container `name`.
    fn process(&self, name: &str, program: &str) -> Result<Arc<Instance>> {
        let state = self.state();
        let made = state
            .containers
            .get(name)
            .filter(|made| made.running.is_some())
            .with_context(|| format!("{name} is not running"))?;
        Ok(made.process(program))
    }

    /// `vendetta …` in container `name`, as its own process there: `agent`
    /// and `schedule` commands, whose output only says whether they did.
    pub(crate) fn vendetta(&self, name: Option<&str>, command: &[String]) -> Result<Ran> {
        let instance = self.process(
            name.context("vendetta runs only in a running container here")?,
            "vendetta",
        )?;
        let cli = <crate::Cli as clap::Parser>::try_parse_from(command)?;
        let ran = instance.run(|| {
            crate::configure(None)?;
            match cli.command {
                Some(crate::Action::Agent { command }) => {
                    vendetta_agents::agents::agent_cli::command(*command)
                }
                Some(crate::Action::Schedule { command }) => {
                    vendetta_scheduler::cli(&vendetta_projects::scheduling::Worker, None, *command)
                }
                _ => {
                    bail!("a world sandbox runs only `vendetta agent` and `schedule`: {command:?}")
                }
            }
        });
        Ok(match ran {
            Ok(()) => Ran {
                code: 0,
                stdout: String::new(),
                stderr: String::new(),
            },
            Err(error) => Ran {
                code: 1,
                stdout: String::new(),
                stderr: format!("{error:#}"),
            },
        })
    }

    /// The reporter, on a thread of container `name`'s instance: the near
    /// end of its stdio.
    fn reporter(&self, name: &str) -> Result<UnixStream> {
        ensure!(
            !self
                .cuts
                .lock()
                .unwrap()
                .iter()
                .any(|cut| cut.container == name && cut.at == At::Good && cut.asked.is_some()),
            "{name} cannot be reached"
        );
        while self.slow.lock().unwrap().contains(name) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let worker = self
            .worker(name)
            .with_context(|| format!("{name} is not running"))?;
        let connect = worker
            .run(crate::control::server::reporter_connect)
            .with_context(|| format!("{name}'s worker does not serve"))?;
        // Its stdio, through a relay that a freeze holds, as a stopped
        // process holds its pipes.
        let (near, relay) = UnixStream::pair()?;
        let (inner, far) = UnixStream::pair()?;
        let output = far.try_clone()?;
        let reporter = Reporter {
            far: far.try_clone()?,
            alive: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            frozen: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        let ways: [(UnixStream, UnixStream, CutBy); 2] = [
            (relay.try_clone()?, inner.try_clone()?, cut_down),
            (inner, relay, cut_up),
        ];
        for (from, to, cut) in ways {
            let frozen = reporter.frozen.clone();
            let (cuts, name) = (self.cuts.clone(), name.to_owned());
            let cut = move |line: &[u8]| {
                let mut cuts = cuts.lock().unwrap();
                !cuts.is_empty()
                    && serde_json::from_slice::<Value>(line)
                        .is_ok_and(|line| cut(&mut cuts, &name, &line))
            };
            vendetta_instance::spawn(move || relay_while_thawed(from, to, &frozen, cut));
        }
        let alive = reporter.alive.clone();
        let quiet = far.try_clone()?;
        if let Some(running) = self
            .state()
            .containers
            .get_mut(name)
            .and_then(|made| made.running.as_mut())
        {
            reporter
                .frozen
                .store(running.paused, std::sync::atomic::Ordering::Release);
            running.reporters.push(reporter);
        }
        worker.run(|| {
            vendetta_instance::Builder::new()
                .name(format!("reporter {name}"))
                .spawn(move || {
                    if let Err(error) = vendetta_people::people::sandboxes::report::serve_with(
                        far,
                        Box::new(output),
                        connect,
                        move || {
                            let _ = quiet.shutdown(std::net::Shutdown::Both);
                        },
                    ) {
                        eprintln!("world: the reporter ended: {error:#}");
                    }
                    alive.store(false, std::sync::atomic::Ordering::Release);
                })
        })?;
        Ok(near)
    }

    /// Container `name`'s running reporters.
    fn reporters<T>(&self, name: &str, f: impl FnOnce(&mut Vec<Reporter>) -> T) -> T {
        let mut state = self.state();
        let running = state
            .containers
            .get_mut(name)
            .and_then(|made| made.running.as_mut())
            .unwrap_or_else(|| panic!("{name} is not running"));
        running.reporters.retain(Reporter::alive);
        f(&mut running.reporters)
    }

    /// Freezes container `name`'s reporters, or thaws them: nothing they
    /// are sent is read, and they say nothing.
    pub(crate) fn freeze(&self, name: &str, frozen: bool) {
        self.reporters(name, |reporters| {
            for reporter in reporters {
                reporter
                    .frozen
                    .store(frozen, std::sync::atomic::Ordering::Release);
            }
        });
    }

    /// Pauses container `name`, or unpauses it: the runtime reads it busy,
    /// and its processes, its reporters among them, are frozen.
    pub(crate) fn pause(&self, name: &str, paused: bool) {
        if let Some(running) = self
            .state()
            .containers
            .get_mut(name)
            .and_then(|made| made.running.as_mut())
        {
            running.paused = paused;
        }
        self.freeze(name, paused);
    }

    /// Ends container `name`'s reporters, as killing their processes does.
    pub(crate) fn end_reporters(&self, name: &str) {
        self.reporters(name, |reporters| {
            for reporter in reporters.drain(..) {
                reporter.end();
            }
        });
    }

    /// Has container `name`'s next reporters take as long to start as this is
    /// `slow`, as through a host's runtime under load.
    pub(crate) fn slow_reporters(&self, name: &str, slow: bool) {
        let mut names = self.slow.lock().unwrap();
        if slow {
            names.insert(name.to_owned());
        } else {
            names.remove(name);
        }
    }

    /// Cuts container `name`'s link by the next request of `method`; several
    /// happen in the order they were asked for.
    pub(crate) fn cut(&self, name: &str, method: &'static str, at: At) {
        self.cuts.lock().unwrap().push(Cut {
            container: name.to_owned(),
            method,
            at,
            asked: None,
        });
    }

    /// The cuts of container `name`'s link that have not happened yet.
    pub(crate) fn cuts_left(&self, name: &str) -> usize {
        let cuts = self.cuts.lock().unwrap();
        cuts.iter()
            .filter(|cut| cut.container == name && (cut.at != At::Good || cut.asked.is_none()))
            .count()
    }

    /// Lets container `name` be linked again after [`At::Good`].
    pub(crate) fn relink(&self, name: &str) {
        self.cuts
            .lock()
            .unwrap()
            .retain(|cut| cut.container != name);
    }

    /// How many reporters run in container `name`, and of those how many
    /// are frozen.
    pub(crate) fn reporter_count(&self, name: &str) -> (usize, usize) {
        self.reporters(name, |reporters| {
            let frozen = reporters
                .iter()
                .filter(|reporter| reporter.frozen.load(std::sync::atomic::Ordering::Acquire))
                .count();
            (reporters.len(), frozen)
        })
    }

    fn answer(&self, request: Request) -> Result<Value> {
        let null = Value::Null;
        Ok(match request {
            Request::Setup { .. } => null,
            Request::ImageUser => json!(ImageUser {
                uid: vendetta_protocol_rt::process::uid(),
                // SAFETY: getgid reads no memory.
                gid: unsafe { libc::getgid() },
            }),
            Request::Describe => json!(Description {
                os: "linux".into(),
                arch: vendetta_provision::arch_name(std::env::consts::ARCH),
                ..Default::default()
            }),
            Request::Containers { names } => {
                let found: BTreeMap<_, _> = names
                    .into_iter()
                    .filter_map(|name| self.status(&name).map(|status| (name, status)))
                    .collect();
                json!(found)
            }
            Request::Create { spec } => {
                self.create(spec)?;
                null
            }
            Request::Start { name } => {
                self.start(&name)?;
                null
            }
            Request::Stop { name } => {
                self.stop(&name)?;
                null
            }
            Request::Remove { name, force } => {
                self.remove(&name, force)?;
                null
            }
            Request::VolumeCreate { name, labels } => {
                std::fs::create_dir_all(self.volume(&name))?;
                self.state
                    .lock()
                    .unwrap()
                    .volumes
                    .insert(name, labels.into_iter().collect());
                null
            }
            Request::Volume { name } => {
                json!(self.state().volumes.get(&name).map(|labels| VolumeInfo {
                    labels: labels.clone()
                }))
            }
            Request::VolumeRemove { name } => {
                ensure!(
                    self.state().volumes.remove(&name).is_some(),
                    "no such volume: {name}"
                );
                let _ = std::fs::remove_dir_all(self.volume(&name));
                null
            }
            Request::Image { reference } => {
                json!(self.image(&reference).map(|id| ImageInfo { id }))
            }
            Request::ImageLabel { .. } => json!(""),
            Request::ImageTag { source, target } => {
                let id = self
                    .image(&source)
                    .with_context(|| format!("{source}: no such image"))?;
                self.state().images.insert(target, id);
                null
            }
            Request::ImageRemove { reference } => {
                let mut state = self.state();
                ensure!(
                    state.images.remove(&reference).is_some(),
                    "{reference}: no such image"
                );
                null
            }
            Request::Images => {
                let state = self.state();
                let mut by_id: BTreeMap<String, Vec<String>> = BTreeMap::new();
                for (tag, id) in &state.images {
                    by_id.entry(id.clone()).or_default().push(tag.clone());
                }
                json!(
                    by_id
                        .into_iter()
                        .map(|(id, tags)| ImageEntry {
                            id,
                            tags,
                            ..Default::default()
                        })
                        .collect::<Vec<_>>()
                )
            }
            Request::RunOnce {
                entrypoint, args, ..
            } => {
                let mut command = vec![entrypoint];
                command.extend(args);
                json!(self.exec(None, None, &command)?)
            }
            Request::Exec {
                name,
                workdir,
                command,
                ..
            } => json!(self.exec(Some(&name), workdir.as_deref(), &command)?),
            Request::ExecCommand { name, .. } => {
                bail!("{name}: a world sandbox has no terminal")
            }
            Request::BuildCommand { tag, .. } => {
                self.record(&tag);
                json!(Argv {
                    argv: vec!["true".into()]
                })
            }
            Request::PullCommand { reference } | Request::SaveCommand { reference } => {
                bail!("{reference}: a world sandbox's image is only built")
            }
            Request::LoadCommand => bail!("a world sandbox's image is only built"),
            Request::Endpoint => json!(Endpoint { socket: None }),
            Request::Stats { .. } => json!({}),
        })
    }

    /// Records image `tag`, as a build does.
    pub(crate) fn record(&self, tag: &str) -> String {
        let mut state = self.state();
        let id = format!("sha256:{:064x}", state.images.len() + 1);
        state.images.insert(tag.to_owned(), id.clone());
        id
    }

    fn image(&self, reference: &str) -> Option<String> {
        let state = self.state();
        state
            .images
            .get(reference)
            .cloned()
            .or_else(|| state.images.values().find(|id| **id == reference).cloned())
    }
}

impl vendetta_provision::Provisioner for Boxes {
    fn call(&self, call: Call) -> Result<Value> {
        self.answer(call.request)
    }
}

impl vendetta_provision::InProcess for Boxes {
    fn stream(&self, request: Request) -> Result<UnixStream> {
        match request {
            Request::ExecCommand { name, command, .. }
                if command.last().map(String::as_str) == Some("sandbox-report") =>
            {
                self.reporter(&name)
            }
            other => bail!("a world sandbox runs only its reporter as a stream, not {other:?}"),
        }
    }
}

/// A host worker whose sandboxes run on [`RUNTIME`], one sandbox project
/// for each of `projects`, each a repository of one commit; created by
/// [`Self::create`].
pub(crate) struct Host {
    pub(crate) worker: Worker,
    pub(crate) boxes: Arc<Boxes>,
    pub(crate) repos: BTreeMap<String, PathBuf>,
    config: PathBuf,
}

/// The tag prefix its sandboxes' containers have.
pub(crate) const PREFIX: &str = "world-";

impl Host {
    /// Starts host `name` with `toml` added to its config.
    pub(crate) fn start(name: &str, projects: &[&str], toml: &str) -> Self {
        Self::start_with(name, projects, toml, &[])
    }

    /// [`Self::start`], with `vars` set for the host (its sandboxes are
    /// given its `VENDETTA_TEST_*` ones, as the fake provisioner gives them).
    pub(crate) fn start_with(
        name: &str,
        projects: &[&str],
        toml: &str,
        vars: &[(&str, &str)],
    ) -> Self {
        let boxes = Boxes::install();
        let (temp, instance) = super::worker::folders(name);
        for (variable, value) in vars {
            instance.set_var(variable, value);
        }
        let dir = temp.path().to_path_buf();
        let mut repos = BTreeMap::new();
        for project in projects {
            let repo = dir.join("repos").join(project);
            std::fs::create_dir_all(&repo).unwrap();
            super::git(&repo, &["init", "-q", "-b", "main"]);
            super::commit(&repo, "README", "hello\n");
            repos.insert((*project).to_owned(), repo);
        }
        // A sandbox's state is read soon after it changes.
        instance.set_var("VENDETTA_TEST_SANDBOX_POLL_MS", "50");
        instance.set_var("VENDETTA_TEST_RESUME_AGAIN_MS", "50");
        instance.run(|| {
            vendetta_people::people::sandboxes::cli::install_as("world");
            let state = vendetta_protocol_rt::state_directory().join("sandboxes");
            std::fs::create_dir_all(&state).unwrap();
            for folder in [
                state.parent().unwrap().parent().unwrap(),
                state.parent().unwrap(),
                &state,
            ] {
                super::private(folder);
            }
            let listed: serde_json::Map<String, Value> = repos
                .iter()
                .map(|(project, repo)| {
                    (
                        project.clone(),
                        json!({"repo": repo, "origin": "existing", "created_ms": 0}),
                    )
                })
                .collect();
            private_file(&state.join("projects.json"), &Value::Object(listed));
            let tag = format!("{PREFIX}sandbox:{}-world", env!("CARGO_PKG_VERSION"));
            let id = boxes.record(&tag);
            private_file(&state.join("image.json"), &json!({"tag": tag, "id": id}));
        });
        let toml = format!(
            "{toml}\n[sandboxes]\nruntime = \"{RUNTIME}\"\nimage = \"{PREFIX}sandbox\"\n\
             registry = \"\"\nprefix = \"{PREFIX}\"\nmemory = \"1g\"\n\
             [plugins.claude-proxy]\nenabled = false\n"
        );
        let worker = Worker::start_in(instance, &dir, Some(temp), &toml, None).unwrap();
        Self {
            config: dir.join("config.toml"),
            worker,
            boxes,
            repos,
        }
    }

    /// Runs `vendetta sandbox COMMAND` as this host's owner does.
    pub(crate) fn sandbox(
        &self,
        command: vendetta_people::people::sandboxes::cli::Command,
    ) -> Result<()> {
        let config = self.config.clone();
        let started = std::time::Instant::now();
        let done = self
            .worker
            .run(|| vendetta_people::people::sandboxes::cli::command(Some(config), command));
        super::trace("a sandbox command", started);
        done
    }

    /// Creates sandbox `name` and waits until its link runs.
    pub(crate) fn create(&self, name: &str) {
        self.sandbox(vendetta_people::people::sandboxes::cli::Command::Create {
            name: name.into(),
        })
        .unwrap();
        self.wait_state(name, "running");
    }

    /// Waits until the host lists sandbox `name` in `state`.
    pub(crate) fn wait_state(&self, name: &str, state: &str) {
        let listed = || self.worker.call("list_sandboxes", json!({}));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let done = || {
            self.worker
                .call("list_sandboxes", json!({}))
                .is_ok_and(|listed| {
                    listed["sandboxes"].as_array().is_some_and(|sandboxes| {
                        sandboxes
                            .iter()
                            .any(|sandbox| sandbox["name"] == name && sandbox["state"] == state)
                    })
                })
        };
        while !done() {
            assert!(
                std::time::Instant::now() < deadline,
                "sandbox {name} {state}: {:?}",
                listed()
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Sandbox `name`'s live agents, as the host lists them.
    pub(crate) fn agents(&self, name: &str) -> Vec<Value> {
        let listed = self.worker.call("list_agents", json!({})).unwrap();
        listed["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|agent| agent["sandbox"]["name"] == name)
            .cloned()
            .collect()
    }

    /// Sandbox `name`'s home (`/home/agent`), running or not.
    pub(crate) fn home(&self, name: &str) -> PathBuf {
        self.boxes
            .inside(&format!("{PREFIX}{name}"), Path::new(HOME))
    }

    /// Sandbox `name`'s worker, as its container runs it.
    pub(crate) fn inside(&self, name: &str) -> Arc<Worker> {
        self.boxes
            .worker(&format!("{PREFIX}{name}"))
            .unwrap_or_else(|| panic!("sandbox {name} does not run"))
    }
}

/// Writes `value` to `path`, private as the worker's state files are.
fn private_file(path: &Path, value: &Value) {
    std::fs::write(path, value.to_string()).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
}

impl Drop for Host {
    /// Its sandboxes' containers stop with it: their processes end.
    fn drop(&mut self) {
        let names: Vec<String> = self.boxes.state().containers.keys().cloned().collect();
        for name in names {
            let _ = self.boxes.stop(&name);
        }
    }
}

mod tests {
    use super::*;

    #[test]
    fn a_host_links_its_sandbox_whose_worker_runs_in_this_process() {
        let host = Host::start("host", &["box"], "");
        host.create("box");
        let inside = host.inside("box");
        assert_ne!(inside.state(), host.worker.state());
        // The clone is the same folder on both sides.
        let clone = inside.run(|| vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap());
        assert!(Path::new(&clone).join(".git").exists(), "{clone}");
        assert_ne!(Path::new(&clone), host.repos["box"]);
        let listed = host.worker.call("list_sandboxes", json!({})).unwrap();
        assert_eq!(listed["sandboxes"][0]["image_current"], true, "{listed}");
        // Stopped, its worker ends; started, a new one links.
        use vendetta_people::people::sandboxes::cli::Command;
        host.sandbox(Command::Stop {
            name: "box".into(),
            person: None,
        })
        .unwrap();
        host.wait_state("box", "stopped");
        assert!(host.boxes.worker("world-box").is_none());
        host.sandbox(Command::Start {
            name: "box".into(),
            person: None,
        })
        .unwrap();
        host.wait_state("box", "running");
        assert!(!Arc::ptr_eq(&inside, &host.inside("box")));
    }

    /// A sandbox stopped while its scheduler still starts stops, and that
    /// scheduler with it, instead of its stop waiting on it forever (#498).
    #[test]
    fn a_sandbox_stops_while_its_scheduler_still_starts() {
        let host = Host::start_with(
            "host",
            &["box"],
            "",
            &[("VENDETTA_TEST_WORLD_SCHEDULER_HELD", "1")],
        );
        host.create("box");
        host.sandbox(vendetta_people::people::sandboxes::cli::Command::Stop {
            name: "box".into(),
            person: None,
        })
        .unwrap();
        host.wait_state("box", "stopped");
    }

    #[test]
    fn an_aborted_setup_leaves_no_tmux_server() {
        const RECORD_ENV: &str = "VENDETTA_TEST_WORLD_ABORT_RECORD";
        if let Some(record_path) = std::env::var_os(RECORD_ENV) {
            let dir = vendetta_layers_testing::tempdir().unwrap();
            let socket = dir.path().join("vendetta");
            let instance = Instance::new("abort-child");
            let _server = TmuxServer::start(&instance, &socket).unwrap();
            let mut new_session = instance.run(tmux_command);
            new_session.arg("-S").arg(&socket).args([
                "new-session",
                "-d",
                "-s",
                "abort",
                "-x",
                "80",
                "-y",
                "24",
            ]);
            let ran = vendetta_provision::bounded(new_session, std::time::Duration::from_secs(10))
                .unwrap();
            assert!(ran.success(), "{}", ran.stderr);
            let pid = _server.pid().unwrap();
            let start = vendetta_protocol_rt::process::process_start(pid);
            let tmp = PathBuf::from(&record_path).with_extension("tmp");
            std::fs::write(&tmp, format!("{pid}\n{start}\n{}\n", socket.display())).unwrap();
            std::fs::rename(&tmp, &record_path).unwrap();
            loop {
                std::thread::park();
            }
        }

        // Part 1: an error mid-Boxes::start after tmux starts drops the guard
        // and leaves no tmux server listening.
        let boxes = Boxes::install();
        let tag = format!("{PREFIX}abort-test:1");
        boxes.record(&tag);
        let name = "abort-err";
        let clone_dir = vendetta_layers_testing::tempdir().unwrap();
        let home_dir = boxes.inside(name, Path::new(HOME));
        boxes
            .make(Spec {
                name: name.into(),
                image: tag,
                labels: Vec::new(),
                memory: "1g".into(),
                cpus: None,
                pids: None,
                volumes: Vec::new(),
                binds: Vec::new(),
                env: vec![
                    (vendetta_protocol::SANDBOX_ENV.into(), name.into()),
                    (
                        "VENDETTA_PROJECT_DIR".into(),
                        clone_dir.path().display().to_string(),
                    ),
                ],
                workdir: clone_dir.path().to_path_buf(),
            })
            .unwrap();
        // Force Boxes::start to fail after tmux has started and created its session.
        std::fs::create_dir_all(home_dir.join(".config/vendetta/config.toml/blocker")).unwrap();
        assert!(boxes.start(name).is_err());
        let failed_socket = boxes
            .folder(name)
            .join("tmux")
            .join(format!("tmux-{}", vendetta_protocol_rt::process::uid()))
            .join(TMUX);
        assert!(
            UnixStream::connect(&failed_socket).is_err(),
            "failed setup left tmux socket listening"
        );
        let _ = boxes.remove(name, true);

        // Part 2: SIGKILL during setup leaves no tmux server running.
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let record = dir.path().join("record");
        let mut child = std::process::Command::new(super::super::own_program())
            .args([
                "--exact",
                "world::sandbox::tests::an_aborted_setup_leaves_no_tmux_server",
            ])
            .env(RECORD_ENV, &record)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let content = loop {
            if let Ok(text) = std::fs::read_to_string(&record) {
                break text;
            }
            if let Some(status) = child.try_wait().unwrap() {
                let mut err = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut stderr, &mut err);
                }
                panic!("abort helper exited early ({status}): {err}");
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for abort helper to start tmux"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        let mut lines = content.lines();
        let pid: u32 = lines.next().unwrap().parse().unwrap();
        let start = lines.next().unwrap().to_owned();
        let socket = PathBuf::from(lines.next().unwrap());
        assert!(UnixStream::connect(&socket).is_ok());
        assert_eq!(vendetta_protocol_rt::process::process_start(pid), start);

        let _ = child.kill();
        let _ = child.wait();

        let gone_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < gone_deadline {
            let alive =
                vendetta_protocol_rt::process::running_start(pid).as_deref() == Some(&start);
            if !alive && UnixStream::connect(&socket).is_err() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!(
            "aborted setup leaked tmux server pid {pid} at {}",
            socket.display()
        );
    }
}

/// Closes every descriptor past stdio in the child so neither a tmux server
/// nor its exit watcher holds the test's locks (`tests/slot`).
fn close_extra_fds(command: &mut std::process::Command) {
    // SAFETY: close_range and close are async-signal-safe and touch no memory.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(command, || {
            #[cfg(target_os = "linux")]
            libc::close_range(3, libc::c_uint::MAX, 0);
            #[cfg(not(target_os = "linux"))]
            for fd in 3..libc::getdtablesize() {
                libc::close(fd);
            }
            Ok(())
        });
    }
}

/// `tmux` with only stdio: a server it starts holds none of this process's
/// other descriptors, such as the build slot's lock `tests/slot` passes on.
fn tmux_command() -> std::process::Command {
    let mut command = vendetta_instance::command("tmux");
    close_extra_fds(&mut command);
    command
}

/// Has container `name`'s scheduler stop, as `schedule stop` does, until its
/// thread ends. A scheduler still starting has not taken its lock, so a stop
/// then finds none running and it would run on, its join waiting forever
/// (#498); one that has taken its lock but not yet named itself is sent the
/// last one's name, as this process's pid and start time read it alive. It
/// is asked again until its thread ends, within a deadline.
fn stop_scheduler(
    name: &str,
    running: &Running,
    scheduling: &std::thread::JoinHandle<Result<()>>,
) -> Result<()> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let stopped = running.scheduler.run(|| {
            vendetta_scheduler::request(
                &vendetta_projects::scheduling::Worker,
                &running.tmux,
                vendetta_scheduler::Command::Stop,
            )
        });
        running.held.release();
        let asked = std::time::Instant::now();
        while asked.elapsed() < std::time::Duration::from_millis(500) {
            if scheduling.is_finished() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        ensure!(
            std::time::Instant::now() < deadline,
            "{name}'s scheduler did not stop: {stopped:?}"
        );
        eprintln!("world: {name}'s scheduler runs on after a stop ({stopped:?}); asked again");
    }
}

/// A scheduler held back from starting until it is released, for at most
/// half a minute.
struct Held {
    held: std::sync::Mutex<bool>,
    released: std::sync::Condvar,
}

impl Held {
    fn new(held: bool) -> Self {
        Self {
            held: std::sync::Mutex::new(held),
            released: std::sync::Condvar::new(),
        }
    }

    fn wait(&self) {
        let held = self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ =
            self.released
                .wait_timeout_while(held, std::time::Duration::from_secs(30), |held| *held);
    }

    fn release(&self) {
        *self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = false;
        self.released.notify_all();
    }
}

/// A container's foreground tmux server (`tmux -D`), killed when dropped or
/// when this process exits for any reason (`SIGKILL`, `abort`, timeout): an
/// out-of-process watcher in its own process group holds the read end of a
/// close-on-exec pipe and kills only the server it started on EOF.
struct TmuxServer {
    socket: PathBuf,
    child: Option<std::process::Child>,
    watcher: Option<std::process::Child>,
}

impl TmuxServer {
    fn start(instance: &Arc<Instance>, socket: &Path) -> Result<Self> {
        let _ = std::fs::remove_file(socket);
        let mut watch = std::process::Command::new("/bin/sh");
        watch
            .args([
                "-c",
                "pid=\n\
                 while IFS= read -r line; do\n\
                     pid=$line\n\
                 done\n\
                 if [ -n \"$pid\" ]; then\n\
                     if [ -d /proc ]; then\n\
                         comm=$(cat \"/proc/$pid/comm\" 2>/dev/null)\n\
                     else\n\
                         comm=$(ps -p \"$pid\" -o comm= 2>/dev/null)\n\
                     fi\n\
                     case \"$comm\" in\n\
                         *tmux*)\n\
                             kill -TERM \"$pid\" 2>/dev/null\n\
                             i=0\n\
                             while kill -0 \"$pid\" 2>/dev/null && [ \"$i\" -lt 25 ]; do\n\
                                 sleep 0.02\n\
                                 i=$((i + 1))\n\
                             done\n\
                             kill -KILL \"$pid\" 2>/dev/null\n\
                             ;;\n\
                     esac\n\
                 else\n\
                     tmux -S \"$1\" kill-server 2>/dev/null\n\
                 fi",
                "tmux-watcher",
            ])
            .arg(socket)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut watch, 0);
        close_extra_fds(&mut watch);
        let watcher = watch.spawn().context("spawning tmux exit watcher")?;
        let mut server = Self {
            socket: socket.to_path_buf(),
            child: None,
            watcher: Some(watcher),
        };

        let mut cmd = instance.run(tmux_command);
        cmd.arg("-D")
            .arg("-S")
            .arg(socket)
            .args(["-f", "/dev/null"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped());
        let child = cmd.spawn().context("spawning tmux server")?;
        let pid = child.id();
        server.child = Some(child);
        if let Some(watcher) = server.watcher.as_mut()
            && let Some(stdin) = watcher.stdin.as_mut()
        {
            use std::io::Write;
            let _ = writeln!(stdin, "{pid}");
            let _ = stdin.flush();
        }

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            if let Some(status) = server
                .child
                .as_mut()
                .expect("just spawned")
                .try_wait()
                .context("checking tmux server")?
            {
                let mut err = String::new();
                if let Some(mut stderr) = server.child.as_mut().and_then(|c| c.stderr.take()) {
                    let _ = std::io::Read::read_to_string(&mut stderr, &mut err);
                }
                bail!("tmux server exited ({status}): {}", err.trim());
            }
            if UnixStream::connect(socket).is_ok() {
                return Ok(server);
            }
            ensure!(
                std::time::Instant::now() < deadline,
                "timed out waiting for tmux server at {}",
                socket.display()
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[cfg(test)]
    fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(std::process::Child::id)
    }
}

impl Drop for TmuxServer {
    fn drop(&mut self) {
        let mut kill = tmux_command();
        kill.arg("-S").arg(&self.socket).arg("kill-server");
        let _ = vendetta_provision::bounded(kill, std::time::Duration::from_secs(10));
        if let Some(mut child) = self.child.take() {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
        if let Some(mut watcher) = self.watcher.take() {
            if let Some(mut stdin) = watcher.stdin.take() {
                use std::io::Write;
                // Child is already reaped above: clear its pid before closing.
                let _ = stdin.write_all(b"\n");
                drop(stdin);
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                match watcher.try_wait() {
                    Ok(Some(_)) | Err(_) => break,
                    Ok(None) if std::time::Instant::now() >= deadline => {
                        let _ = watcher.kill();
                        let _ = watcher.wait();
                        break;
                    }
                    Ok(None) => std::thread::sleep(std::time::Duration::from_millis(5)),
                }
            }
        }
    }
}

/// A reporter in a container: its end of its stdio, whether it still runs,
/// and whether it is frozen.
struct Reporter {
    far: UnixStream,
    alive: Arc<std::sync::atomic::AtomicBool>,
    frozen: Arc<std::sync::atomic::AtomicBool>,
}

impl Reporter {
    fn alive(&self) -> bool {
        self.alive.load(std::sync::atomic::Ordering::Acquire)
    }

    /// Ends it: its input closes, as its process's would.
    fn end(self) {
        self.frozen
            .store(false, std::sync::atomic::Ordering::Release);
        let _ = self.far.shutdown(std::net::Shutdown::Both);
    }
}

/// Whether a line of container `name`'s link cuts it.
type CutBy = fn(&mut Vec<Cut>, &str, &Value) -> bool;

/// Whether container `name`'s link is cut before this line of its host's.
fn cut_down(cuts: &mut Vec<Cut>, name: &str, line: &Value) -> bool {
    let Some(at) = cuts.iter().position(|cut| cut.container == name) else {
        return false;
    };
    let (cut, frame) = (&mut cuts[at], &line["frame"]["frame"]);
    if cut.asked.is_some() || frame["method"] != cut.method {
        return false;
    }
    cut.asked = line["frame"]["c"].as_u64().zip(frame["id"].as_u64());
    let when = cut.at;
    match when {
        At::Request => {
            cuts.remove(at);
            true
        }
        At::Answer => false,
        At::Good => true,
    }
}

/// Whether container `name`'s link is cut before this line of its reporter's.
fn cut_up(cuts: &mut Vec<Cut>, name: &str, line: &Value) -> bool {
    let frame = &line["frame"]["frame"];
    let answered = line["frame"]["c"].as_u64().zip(frame["id"].as_u64());
    let at = cuts.iter().position(|cut| cut.container == name);
    let cut = at.filter(|at| {
        cuts[*at].at == At::Answer
            && frame["type"] == "response"
            && answered.is_some()
            && cuts[*at].asked == answered
    });
    cut.map(|at| cuts.remove(at)).is_some()
}

/// Copies `from` to `to` line by line until either ends, holding each while
/// `frozen`; a line that `cut` names ends both.
fn relay_while_thawed(
    from: UnixStream,
    mut to: UnixStream,
    frozen: &std::sync::atomic::AtomicBool,
    cut: impl Fn(&[u8]) -> bool,
) {
    use std::io::{BufRead, Write};
    let mut from = std::io::BufReader::with_capacity(64 << 10, from);
    let mut line = Vec::new();
    while from.read_until(b'\n', &mut line).is_ok_and(|read| read > 0) {
        while frozen.load(std::sync::atomic::Ordering::Acquire) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if cut(&line) {
            let _ = from.get_ref().shutdown(std::net::Shutdown::Both);
            let _ = to.shutdown(std::net::Shutdown::Both);
            return;
        }
        if to.write_all(&line).is_err() {
            break;
        }
        line.clear();
    }
    let _ = to.shutdown(std::net::Shutdown::Write);
}
