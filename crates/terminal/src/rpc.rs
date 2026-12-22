//! A terminal as its own process: it serves [`Backend`] on a private socket, one
//! JSON line per request and per response, and any process of this user's
//! Vendetta reaches it by a [`Remote`]. A connection lost after a request was
//! written is uncertain: the terminal may have acted, so nothing here retries.
use crate::{
    Backend, Input, LaunchDestination, LaunchReceipt, Pane, Pin, Root, Scope, Screen, Session,
    TerminalRef, Viewport, program::Programs,
};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_protocol::Failed;
use vendetta_protocol_rt::{Uncertain, acting, bounded::Within, certain};

/// A screen or a long paste fits; anything larger is refused.
const MAX_LINE: u64 = 64 * 1024 * 1024;
/// How long one terminal control call (capture, paste, key burst) waits.
pub const INPUT_TIMEOUT: Duration = Duration::from_secs(10);
const TIMEOUT: Duration = INPUT_TIMEOUT;
/// How long an owner check waits for a terminal to name its hosts.
const HOSTS_BY: Duration = Duration::from_secs(1);
/// A launch waits on its terminal to answer with the new pane.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Request {
    Hello,
    ServerKey,
    Panes,
    Hosts,
    Sessions,
    Capture {
        pane: TerminalRef,
        lines: u32,
    },
    Screen {
        pane: TerminalRef,
        viewer_tty: Option<String>,
    },
    InputActivity {
        server: String,
        pane: String,
        shown: TerminalRef,
    },
    InputRevisions,
    Input {
        pin: Pin,
        input: Input,
    },
    LaunchProject {
        destination: crate::Destination,
    },
    Place {
        cwd: String,
        destination: crate::Destination,
        command: Vec<String>,
    },
    Root {
        location: TerminalRef,
    },
    Viewports,
    CurrentViewport {
        viewport: Option<String>,
        pid: u32,
    },
    CurrentPane {
        pid: u32,
    },
    GraphicsPass,
    Open {
        viewport: Option<String>,
        location: TerminalRef,
    },
    Zoom {
        viewport: Option<String>,
        location: TerminalRef,
        zoomed: bool,
    },
    Fit {
        #[serde(default)]
        viewport: Option<String>,
        location: TerminalRef,
        width: u16,
        height: u16,
    },
    Unfit {
        location: TerminalRef,
        rezoom: bool,
    },
    CreateSession {
        name: String,
        cwd: String,
    },
    Rename {
        scope: Scope,
        location: TerminalRef,
        name: String,
    },
    Close {
        scope: Scope,
        location: TerminalRef,
    },
    Popup {
        viewport: String,
        title: String,
        command: Vec<String>,
    },
    NativeChooser {
        viewport: Option<String>,
    },
    RecentPanes,
    AttachCommand {
        location: TerminalRef,
    },
    Placement {
        pid: u32,
        start: String,
        #[serde(default)]
        terminal: Vec<String>,
    },
    Shortcut {
        window: u32,
        key: String,
        action: String,
        program: Vec<String>,
    },
    Float {
        command: Vec<String>,
    },
}

impl Request {
    /// Whether it changes something, so that one cut off may have: a read cut
    /// off did nothing.
    fn acts(&self) -> bool {
        !matches!(
            self,
            Self::Hello
                | Self::ServerKey
                | Self::Panes
                | Self::Hosts
                | Self::Sessions
                | Self::Capture { .. }
                | Self::Screen { .. }
                | Self::InputActivity { .. }
                | Self::InputRevisions
                | Self::LaunchProject { .. }
                | Self::Root { .. }
                | Self::Viewports
                | Self::CurrentViewport { .. }
                | Self::CurrentPane { .. }
                | Self::GraphicsPass
                | Self::RecentPanes
                | Self::AttachCommand { .. }
                | Self::Placement { .. }
        )
    }
}

#[derive(Serialize, Deserialize)]
struct Hello {
    kind: String,
    persistent: bool,
}

/// The directory terminal sockets live in, for every state directory of this user.
fn terminals_directory() -> Result<PathBuf> {
    let control = vendetta_protocol_rt::socket_path()?;
    let root = control
        .parent()
        .and_then(Path::parent)
        .context("Invalid control socket")?;
    Ok(root.join("terminals"))
}

/// A shared terminal's socket: as short as the control socket's path, beside the
/// others of its state directory.
pub fn shared_socket(kind: &str) -> Result<PathBuf> {
    let control = vendetta_protocol_rt::socket_path()?;
    let name = control.file_stem().context("Invalid control socket")?;
    Ok(terminals_directory()?.join(format!("{}-{kind}.sock", name.to_string_lossy())))
}

/// Serve `backend` on this user's socket for its kind until the process ends,
/// where every Vendetta process of this user finds it.
pub fn serve(backend: Arc<dyn Backend>) -> Result<PathBuf> {
    serve_with(backend, None)
}

/// [`serve`], its panes carrying the program status `programs` reads of
/// them, for a terminal plugin whose terminal keeps none itself.
pub fn serve_with(
    backend: Arc<dyn Backend>,
    programs: Option<Arc<dyn Programs>>,
) -> Result<PathBuf> {
    let path = shared_socket(&backend.kind())?;
    serve_at(&path, backend, programs)?;
    Ok(path)
}

/// Serve `backend` at `path`. Each connection runs on its own thread, so a slow
/// popup holds up nothing.
fn serve_at(
    path: &Path,
    backend: Arc<dyn Backend>,
    programs: Option<Arc<dyn Programs>>,
) -> Result<()> {
    let directory = path.parent().context("Invalid terminal socket")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    // One still running answers, and a stale file refuses.
    if UnixStream::connect(path).is_ok() {
        bail!("Another {} terminal is running", backend.kind());
    }
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path).context("Could not bind the terminal socket")?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    vendetta_instance::Builder::new()
        .name("terminal-accept".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let backend = backend.clone();
                let programs = programs.clone();
                let _ = vendetta_instance::Builder::new()
                    .name("terminal-connection".into())
                    .spawn(move || connection(stream, backend.as_ref(), programs.as_deref()));
            }
        })?;
    Ok(())
}

fn connection(
    stream: UnixStream,
    backend: &dyn Backend,
    programs: Option<&dyn Programs>,
) -> Result<()> {
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream.take(MAX_LINE));
    let mut line = String::new();
    while {
        line.clear();
        reader.get_mut().set_limit(MAX_LINE);
        reader.read_line(&mut line)? > 0
    } {
        let answer = match serde_json::from_str::<Request>(&line) {
            Ok(Request::Panes) if let Some(programs) = programs => match backend.panes() {
                Ok(mut panes) => {
                    for pane in panes.iter_mut().filter(|pane| pane.program.is_none()) {
                        pane.program = programs.status(&pane.id, pane.pid);
                    }
                    serde_json::json!({"ok": panes})
                }
                Err(error) => failed(&error)?,
            },
            Ok(request) => match answer(backend, request) {
                Ok(value) => serde_json::json!({"ok": value}),
                Err(error) => failed(&error)?,
            },
            Err(error) => failed(&anyhow!("Invalid request: {error}"))?,
        };
        let mut text = serde_json::to_vec(&answer)?;
        text.push(b'\n');
        writer.write_all(&text)?;
    }
    Ok(())
}

fn failed(error: &anyhow::Error) -> Result<Value> {
    Ok(serde_json::to_value(Failed::of(error))?)
}

/// What `request` answers on `backend`.
pub fn answer(backend: &dyn Backend, request: Request) -> Result<Value> {
    fn json(value: impl Serialize) -> Result<Value> {
        Ok(serde_json::to_value(value)?)
    }
    fn strs(command: &[String]) -> Vec<&str> {
        command.iter().map(String::as_str).collect()
    }
    match request {
        Request::Hello => json(Hello {
            kind: backend.kind(),
            persistent: backend.persistent(),
        }),
        Request::ServerKey => json(backend.server_key()?),
        Request::Panes => json(backend.panes()?),
        Request::Hosts => json(backend.hosts()?),
        Request::Sessions => json(backend.sessions()?),
        Request::Capture { pane, lines } => json(backend.capture(&pane, lines)?),
        Request::Screen { pane, viewer_tty } => json(backend.screen(&pane, viewer_tty.as_deref())?),
        Request::InputActivity {
            server,
            pane,
            shown,
        } => json(backend.input_activity(&server, &pane, &shown)?),
        Request::InputRevisions => json(backend.input_revisions()),
        Request::Input { pin, input } => json(backend.input(&pin, &input)?),
        Request::LaunchProject { destination } => {
            json(backend.launch_project(&destination.borrowed())?)
        }
        Request::Place {
            cwd,
            destination,
            command,
        } => json(backend.place(&cwd, destination.borrowed(), &strs(&command))?),
        Request::Root { location } => json(backend.root(&location)?),
        Request::Viewports => json(backend.viewports()?),
        Request::CurrentViewport { viewport, pid } => {
            json(backend.current_viewport(viewport.as_deref(), pid)?)
        }
        Request::CurrentPane { pid } => json(backend.current_pane(pid)?),
        Request::GraphicsPass => json(backend.graphics_pass()?),
        Request::Open { viewport, location } => json(backend.open(viewport.as_deref(), &location)?),
        Request::Zoom {
            viewport,
            location,
            zoomed,
        } => json(backend.zoom(viewport.as_deref(), &location, zoomed)?),
        Request::Fit {
            viewport,
            location,
            width,
            height,
        } => json(backend.fit(viewport.as_deref(), &location, width, height)?),
        Request::Unfit { location, rezoom } => json(backend.unfit(&location, rezoom)?),
        Request::CreateSession { name, cwd } => json(backend.create_session(&name, &cwd)?),
        Request::Rename {
            scope,
            location,
            name,
        } => json(backend.rename(scope, &location, &name)?),
        Request::Close { scope, location } => json(backend.close(scope, &location)?),
        Request::Popup {
            viewport,
            title,
            command,
        } => json(backend.popup(&viewport, &title, &strs(&command))?),
        Request::NativeChooser { viewport } => json(backend.native_chooser(viewport.as_deref())?),
        Request::RecentPanes => json(backend.recent_panes()?),
        Request::AttachCommand { location } => json(backend.attach_command(&location)?),
        Request::Placement {
            pid,
            start,
            terminal,
        } => json(backend.placement(pid, &start, &terminal)?),
        Request::Shortcut {
            window,
            key,
            action,
            program,
        } => json(backend.shortcut(window, &key, &action, &program)?),
        Request::Float { command } => json(backend.float(&command)?),
    }
}

/// A terminal in another process.
pub struct Remote {
    path: PathBuf,
    hello: Hello,
    idle: vendetta_protocol_rt::idle::Idle,
    /// Its socket file as it answered its hello: a restarted terminal binds a new one.
    file: Option<(u64, u64)>,
    /// When it last answered a call whole.
    answered: std::sync::Mutex<Instant>,
}

/// A socket file's device and inode.
fn file_of(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).ok().map(|meta| (meta.dev(), meta.ino()))
}

/// One socket's terminal, if any, with whether it is new.
type Found = Option<(Arc<Remote>, bool)>;

/// The most sockets one discovery asks at once, each on a thread.
const DISCOVERED_MOST: usize = 16;

/// Whether `error` says nothing listens at the socket: its file gone, or
/// refused.
fn not_listening(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.downcast_ref::<std::io::Error>().is_some_and(|error| {
            matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            )
        })
    })
}

/// How long a connection to a terminal is kept between calls.
const KEPT: Duration = Duration::from_secs(20);
/// The most connections kept to one terminal.
const KEPT_MOST: usize = 4;

impl Remote {
    /// The terminal serving `path`, if it answers.
    pub fn connect(path: &Path) -> Result<Self> {
        Self::connect_within(path, TIMEOUT)
    }

    /// [`Remote::connect`], answered within `timeout`.
    fn connect_within(path: &Path, timeout: Duration) -> Result<Self> {
        let file = file_of(path);
        let idle = vendetta_protocol_rt::idle::Idle::new(KEPT_MOST, KEPT);
        let hello = call_on(path, &idle, &Request::Hello, timeout)?;
        Ok(Self {
            path: path.to_owned(),
            hello,
            idle,
            file,
            answered: std::sync::Mutex::new(Instant::now()),
        })
    }

    /// Its server key, answered by `deadline`.
    pub fn server_key_by(&self, deadline: Instant) -> Result<String> {
        let left = deadline.saturating_duration_since(Instant::now());
        anyhow::ensure!(!left.is_zero(), "The terminal was not asked in time");
        self.call_within(&Request::ServerKey, left)
    }

    /// How many connections it keeps now.
    pub fn kept(&self) -> usize {
        self.idle.len()
    }

    /// The terminals serving this user's directory, as told by `deadline`;
    /// one not answered by then is not found this time. A socket no one listens on is a
    /// terminal that is not running. One of `known` at the same socket whose
    /// kept connection still stands is the same process serving it: it is
    /// kept, not asked its hello again; so is one whose new hello is not
    /// answered in time. The others are new, with `fresh` true. Each socket is
    /// asked on a thread of its own, known ones first, so one that never
    /// answers holds up no other.
    pub fn discover(known: &[Arc<Self>], deadline: Instant) -> Vec<(Arc<Self>, bool)> {
        let (Ok(directory), Ok(control)) =
            (terminals_directory(), vendetta_protocol_rt::socket_path())
        else {
            return Vec::new();
        };
        let prefix = control
            .file_stem()
            .map(|name| format!("{}-", name.to_string_lossy()))
            .unwrap_or_default();
        let Ok(entries) = fs::read_dir(directory) else {
            return Vec::new();
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "sock")
            })
            .collect();
        let known_at = |path: &Path| known.iter().find(|remote| remote.path == path);
        paths.sort_by_key(|path| known_at(path).is_none());
        // Past the most asked at once, a known terminal stays as it was.
        let mut terminals: Vec<(Arc<Self>, bool)> = paths
            .iter()
            .skip(DISCOVERED_MOST)
            .filter_map(|path| Some((known_at(path)?.clone(), false)))
            .collect();
        let answers: Vec<Found> = std::thread::scope(|scope| {
            let asked: Vec<_> = paths
                .iter()
                .take(DISCOVERED_MOST)
                .map(|path| {
                    let known = known_at(path);
                    vendetta_instance::scoped(scope, move || Self::found(path, known, deadline))
                })
                .collect();
            asked
                .into_iter()
                .map(|thread| thread.join().ok().flatten())
                .collect()
        });
        terminals.extend(answers.into_iter().flatten());
        terminals.sort_by(|left, right| left.0.hello.kind.cmp(&right.0.hello.kind));
        terminals
    }

    /// What one socket is: `known`, still standing or not answering in time;
    /// a new terminal; or none, nothing listening.
    fn found(path: &Path, known: Option<&Arc<Self>>, deadline: Instant) -> Found {
        if let Some(kept) = known.filter(|remote| remote.standing()) {
            return Some((kept.clone(), false));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let answer = if left.is_zero() {
            Err(anyhow!("The terminal was not asked in time"))
        } else {
            Self::connect_within(path, left)
        };
        match answer {
            Ok(remote) => Some((Arc::new(remote), true)),
            Err(error) if not_listening(&error) => None,
            Err(_) => known.map(|kept| (kept.clone(), false)),
        }
    }

    /// Whether the process that answered its hello serves its socket still:
    /// the same socket file, and a kept connection still sound or a call
    /// answered lately, as one that is lent out while it is being asked is.
    fn standing(&self) -> bool {
        self.file.is_some()
            && file_of(&self.path) == self.file
            && (self.idle.any_sound()
                || self
                    .answered
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .elapsed()
                    < KEPT)
    }

    fn call<T: DeserializeOwned>(&self, request: &Request) -> Result<T> {
        self.call_within(request, TIMEOUT)
    }

    fn call_within<T: DeserializeOwned>(&self, request: &Request, timeout: Duration) -> Result<T> {
        let answer = call_on(&self.path, &self.idle, request, timeout).map_err(|error| {
            if request.acts() {
                error
            } else {
                certain(error)
            }
        })?;
        *self.answered.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        Ok(answer)
    }
}

/// `request` on a connection `idle` kept, else a new one to `path`, answered
/// whole within `timeout` however slowly the terminal reads or writes; one
/// answered whole is kept again, one that failed or timed out never.
fn call_on<T: DeserializeOwned>(
    path: &Path,
    idle: &vendetta_protocol_rt::idle::Idle,
    request: &Request,
    timeout: Duration,
) -> Result<T> {
    let deadline = Instant::now() + timeout;
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    let stream = match idle.take() {
        // A kept connection the terminal closed between its check and this write (it
        // restarted) took nothing: the call goes once more on a connection of its own.
        Some(kept) => match Within::new(&kept, deadline).write_all(&line) {
            Err(error) if vendetta_protocol_rt::idle::closed_by_peer(&error) => {
                fresh(path, &line, deadline)?
            }
            sent => sent.map(|()| kept).map_err(uncertain)?,
        },
        None => fresh(path, &line, deadline)?,
    };
    let mut reader = BufReader::new(Within::new(&stream, deadline).take(MAX_LINE));
    let mut answer = String::new();
    let read = reader.read_line(&mut answer).map_err(uncertain)?;
    if read == 0 {
        return Err(Uncertain("The terminal ended before answering".into()).into());
    }
    if answer.ends_with('\n') && reader.buffer().is_empty() {
        drop(reader);
        idle.give(stream);
    }
    let mut answer: Value =
        serde_json::from_str(&answer).map_err(|error| uncertain(error.into()))?;
    if answer.get("error").is_some() {
        let failed: Failed =
            serde_json::from_value(answer).map_err(|error| uncertain(error.into()))?;
        return Err(failed.into_error(anyhow::Error::msg));
    }
    acting(|| Ok(serde_json::from_value(answer["ok"].take())?))
}

/// `line` sent by `deadline` on a connection of its own.
fn fresh(path: &Path, line: &[u8], deadline: Instant) -> Result<UnixStream> {
    // Nothing was sent until the connection stands; refusing here is certain.
    let stream = vendetta_protocol_rt::bounded::connect(path, deadline)
        .context("The terminal is not running")?;
    Within::new(&stream, deadline)
        .write_all(line)
        .map_err(uncertain)?;
    Ok(stream)
}

fn uncertain(error: std::io::Error) -> anyhow::Error {
    Uncertain(format!("The terminal may have acted: {error}")).into()
}

fn owned(command: &[&str]) -> Vec<String> {
    command.iter().map(|part| (*part).to_owned()).collect()
}

impl Backend for Remote {
    fn kind(&self) -> String {
        self.hello.kind.clone()
    }

    fn persistent(&self) -> bool {
        self.hello.persistent
    }

    fn server_key(&self) -> Result<String> {
        self.call(&Request::ServerKey)
    }

    fn panes(&self) -> Result<Vec<Pane>> {
        self.call(&Request::Panes)
    }

    fn hosts(&self) -> Result<Vec<String>> {
        self.call_within(&Request::Hosts, HOSTS_BY)
    }

    fn sessions(&self) -> Result<(String, Vec<Session>)> {
        self.call(&Request::Sessions)
    }

    fn capture(&self, pane: &TerminalRef, lines: u32) -> Result<String> {
        self.call(&Request::Capture {
            pane: pane.clone(),
            lines,
        })
    }

    fn screen(&self, pane: &TerminalRef, viewer_tty: Option<&str>) -> Result<Screen> {
        self.call(&Request::Screen {
            pane: pane.clone(),
            viewer_tty: viewer_tty.map(str::to_owned),
        })
    }

    fn input_activity(&self, server: &str, pane: &str, shown: &TerminalRef) -> Result<String> {
        self.call(&Request::InputActivity {
            server: server.to_owned(),
            pane: pane.to_owned(),
            shown: shown.clone(),
        })
    }

    fn input_revisions(&self) -> String {
        self.call(&Request::InputRevisions).unwrap_or_default()
    }

    fn input(&self, pin: &Pin, input: &Input) -> Result<()> {
        self.call(&Request::Input {
            pin: pin.clone(),
            input: input.clone(),
        })
    }

    fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String> {
        self.call(&Request::LaunchProject {
            destination: destination.owned(),
        })
    }

    fn place(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        self.call_within(
            &Request::Place {
                cwd: cwd.to_owned(),
                destination: destination.owned(),
                command: owned(command),
            },
            LAUNCH_TIMEOUT,
        )
    }

    fn root(&self, location: &TerminalRef) -> Result<Root> {
        self.call(&Request::Root {
            location: location.clone(),
        })
    }

    fn viewports(&self) -> Result<Vec<Viewport>> {
        self.call(&Request::Viewports)
    }

    fn current_viewport(&self, viewport: Option<&str>, pid: u32) -> Result<Option<String>> {
        self.call(&Request::CurrentViewport {
            viewport: viewport.map(str::to_owned),
            pid,
        })
    }

    fn current_pane(&self, pid: u32) -> Result<Option<String>> {
        self.call(&Request::CurrentPane { pid })
    }

    fn graphics_pass(&self) -> Result<bool> {
        self.call(&Request::GraphicsPass)
    }

    fn open(&self, viewport: Option<&str>, location: &TerminalRef) -> Result<()> {
        self.call(&Request::Open {
            viewport: viewport.map(str::to_owned),
            location: location.clone(),
        })
    }

    fn zoom(&self, viewport: Option<&str>, location: &TerminalRef, zoomed: bool) -> Result<()> {
        self.call(&Request::Zoom {
            viewport: viewport.map(str::to_owned),
            location: location.clone(),
            zoomed,
        })
    }

    fn fit(
        &self,
        viewport: Option<&str>,
        location: &TerminalRef,
        width: u16,
        height: u16,
    ) -> Result<()> {
        self.call(&Request::Fit {
            viewport: viewport.map(str::to_owned),
            location: location.clone(),
            width,
            height,
        })
    }

    fn unfit(&self, location: &TerminalRef, rezoom: bool) -> Result<()> {
        self.call(&Request::Unfit {
            location: location.clone(),
            rezoom,
        })
    }

    fn create_session(&self, name: &str, cwd: &str) -> Result<TerminalRef> {
        self.call_within(
            &Request::CreateSession {
                name: name.to_owned(),
                cwd: cwd.to_owned(),
            },
            LAUNCH_TIMEOUT,
        )
    }

    fn rename(&self, scope: Scope, location: &TerminalRef, name: &str) -> Result<()> {
        self.call(&Request::Rename {
            scope,
            location: location.clone(),
            name: name.to_owned(),
        })
    }

    fn close(&self, scope: Scope, location: &TerminalRef) -> Result<()> {
        self.call(&Request::Close {
            scope,
            location: location.clone(),
        })
    }

    fn popup(&self, viewport: &str, title: &str, command: &[&str]) -> Result<()> {
        // tmux's popup returns when it closes, which is the owner's to decide.
        self.call_within(
            &Request::Popup {
                viewport: viewport.to_owned(),
                title: title.to_owned(),
                command: owned(command),
            },
            Duration::from_secs(60 * 60 * 24),
        )
    }

    fn native_chooser(&self, viewport: Option<&str>) -> Result<()> {
        self.call(&Request::NativeChooser {
            viewport: viewport.map(str::to_owned),
        })
    }

    fn recent_panes(&self) -> Result<Vec<String>> {
        self.call(&Request::RecentPanes)
    }

    fn attach_command(&self, location: &TerminalRef) -> Result<Option<Vec<String>>> {
        self.call(&Request::AttachCommand {
            location: location.clone(),
        })
    }

    fn placement(
        &self,
        pid: u32,
        start: &str,
        terminal: &[String],
    ) -> Result<Option<crate::Placement>> {
        self.call(&Request::Placement {
            pid,
            start: start.to_owned(),
            terminal: terminal.to_vec(),
        })
    }

    fn shortcut(&self, window: u32, key: &str, action: &str, program: &[String]) -> Result<bool> {
        self.call(&Request::Shortcut {
            window,
            key: key.to_owned(),
            action: action.to_owned(),
            program: program.to_vec(),
        })
    }

    fn float(&self, command: &[String]) -> Result<bool> {
        self.call(&Request::Float {
            command: command.to_vec(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in terminal at a fresh socket, `serve` run for each connection.
    fn stand_in(serve: impl Fn(UnixStream) + Send + 'static) -> (PathBuf, tempfile::TempDir) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("t.sock");
        let listener = UnixListener::bind(&path).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                serve(stream);
            }
        });
        (path, directory)
    }

    const WAIT: Duration = Duration::from_millis(300);

    fn kept() -> vendetta_protocol_rt::idle::Idle {
        vendetta_protocol_rt::idle::Idle::new(KEPT_MOST, KEPT)
    }

    #[test]
    fn a_terminal_that_trickles_its_answer_is_cut_off_at_the_deadline() {
        let (path, _gone) = stand_in(|stream| {
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            // sleep-ok: the stand-in's pace is what is under test.
            while (&stream).write_all(b" ").is_ok() {
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let started = std::time::Instant::now();
        let error = call_on::<Value>(&path, &kept(), &Request::Hello, WAIT).unwrap_err();
        assert!(error.downcast_ref::<Uncertain>().is_some(), "{error:#}");
        assert!(started.elapsed() < WAIT + Duration::from_secs(3));
    }

    #[test]
    fn a_terminal_that_never_answers_is_cut_off_at_the_deadline() {
        let (path, _gone) = stand_in(|stream| {
            let _held = stream;
            std::thread::park();
        });
        let started = std::time::Instant::now();
        let idle = kept();
        let error = call_on::<Value>(&path, &idle, &Request::Hello, WAIT).unwrap_err();
        assert!(error.downcast_ref::<Uncertain>().is_some(), "{error:#}");
        assert!(idle.is_empty(), "a call that timed out keeps no connection");
        let took = started.elapsed();
        assert!(
            took >= WAIT && took < WAIT + Duration::from_secs(3),
            "{took:?}"
        );
    }

    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A terminal that answers its hello and every other call with a server
    /// key, counting the connections it accepts.
    fn terminal(path: &Path) -> Arc<AtomicUsize> {
        terminal_closing(path, false)
    }

    /// [`terminal`], which with `closing` stops reading each connection after
    /// its first call while keeping it open: a write to it fails as one to a
    /// restarted terminal's does, with nothing to read before it.
    fn terminal_closing(path: &Path, closing: bool) -> Arc<AtomicUsize> {
        let accepted = Arc::new(AtomicUsize::new(0));
        let listener = UnixListener::bind(path).unwrap();
        let counted = accepted.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                counted.fetch_add(1, Ordering::SeqCst);
                std::thread::spawn(move || {
                    let mut writer = stream.try_clone().unwrap();
                    for line in BufReader::new(stream).lines() {
                        let Ok(line) = line else { return };
                        let answer = if line.contains(r#""hello""#) {
                            serde_json::json!({"ok": {"kind": "fake", "persistent": false}})
                        } else {
                            serde_json::json!({"ok": "fake,1"})
                        };
                        let mut text = serde_json::to_vec(&answer).unwrap();
                        text.push(b'\n');
                        writer.write_all(&text).unwrap();
                        if closing {
                            writer.shutdown(std::net::Shutdown::Read).unwrap();
                            // Kept open, so the other end sees no hangup.
                            loop {
                                std::thread::park();
                            }
                        }
                    }
                });
            }
        });
        accepted
    }

    #[test]
    fn calls_one_after_another_share_one_kept_connection() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fake.sock");
        let accepted = terminal(&path);
        let remote = Remote::connect(&path).unwrap();
        for _ in 0..5 {
            assert_eq!(remote.server_key().unwrap(), "fake,1");
        }
        assert_eq!(accepted.load(Ordering::SeqCst), 1);
        assert_eq!(remote.kept(), 1);
        assert!(remote.standing());
    }

    /// What was cut off after a terminal had it may have acted; a read did
    /// nothing, and an error it answers says which it is.
    #[test]
    fn only_a_request_that_acts_is_uncertain_once_the_terminal_had_it() {
        let remote = |answer: &'static str| {
            let (path, gone) = stand_in(move |stream| {
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|read| read > 0) {
                    let hello = r#"{"ok":{"kind":"fake","persistent":false}}"#;
                    let known = line.contains(r#""hello""#);
                    let answer = if known { hello } else { answer };
                    let _ = (&stream).write_all(answer.as_bytes());
                    let _ = (&stream).write_all(if answer.is_empty() { b"" } else { b"\n" });
                    if !known {
                        return;
                    }
                    line.clear();
                }
            });
            (Remote::connect(&path).unwrap(), gone)
        };
        let pane = TerminalRef::new("fake,1".into(), "$1:@1.%1".into());
        for (answer, acted, read) in [
            ("", true, false),
            ("no answer", true, false),
            (r#"{"error":"Lost","uncertain":true}"#, true, false),
            (r#"{"error":"The outcome is uncertain"}"#, false, false),
        ] {
            let (terminal, _gone) = remote(answer);
            let error = terminal.close(Scope::Pane, &pane).unwrap_err();
            let known = error.downcast_ref::<Uncertain>().is_none();
            assert_eq!(!known, acted, "{answer}: {error:#}");
            let (terminal, _gone) = remote(answer);
            let error = terminal.capture(&pane, 0).unwrap_err();
            let known = error.downcast_ref::<Uncertain>().is_none();
            assert_eq!(!known, read, "{answer}: {error:#}");
        }
    }

    /// An instance whose terminals directory is in `directory`, and the
    /// socket a terminal of `kind` serves there.
    fn terminals_in(directory: &Path) -> Arc<vendetta_instance::Instance> {
        use std::os::unix::fs::DirBuilderExt;
        let instance = vendetta_instance::Instance::new("discovery");
        for (variable, folder) in [("XDG_RUNTIME_DIR", "run"), ("XDG_STATE_HOME", "state")] {
            let folder = directory.join(folder);
            fs::DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(&folder)
                .unwrap();
            instance.set_var(variable, folder);
        }
        instance
    }

    fn socket_of(kind: &str) -> PathBuf {
        use std::os::unix::fs::DirBuilderExt;
        let socket = shared_socket(kind).unwrap();
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(socket.parent().unwrap())
            .unwrap();
        socket
    }

    #[test]
    fn a_socket_that_never_answers_neither_starves_nor_drops_a_known_terminal() {
        let directory = tempfile::tempdir().unwrap();
        let _entered = terminals_in(directory.path()).enter();
        // Accepts into its backlog, never reads: its hello waits out the deadline.
        let _hung = UnixListener::bind(socket_of("hung")).unwrap();
        // Kitty, known from an earlier discovery, idle past KEPT: no longer standing.
        let kitty = socket_of("kitty");
        let _kitty = terminal(&kitty);
        let known = Arc::new(Remote::connect(&kitty).unwrap());
        drop(known.idle.take());
        *known.answered.lock().unwrap() = Instant::now() - KEPT * 2;
        assert!(!known.standing());

        let discovered = Remote::discover(std::slice::from_ref(&known), Instant::now() + WAIT);
        let found: Vec<_> = discovered
            .iter()
            .map(|(remote, _)| remote.path.clone())
            .collect();
        assert_eq!(
            found,
            std::slice::from_ref(&kitty),
            "Kitty found, the hung socket not"
        );

        // Kitty itself no longer answering in time: kept as it was, not dropped.
        fs::remove_file(&kitty).unwrap();
        let _stalled = UnixListener::bind(&kitty).unwrap();
        let discovered = Remote::discover(std::slice::from_ref(&known), Instant::now() + WAIT);
        assert!(
            discovered
                .iter()
                .any(|(remote, fresh)| Arc::ptr_eq(remote, &known) && !fresh)
        );

        // Nothing listening there any more: gone.
        drop(_stalled);
        fs::remove_file(&kitty).unwrap();
        let discovered = Remote::discover(&[known], Instant::now() + WAIT);
        assert!(discovered.is_empty());
    }

    #[test]
    fn a_terminal_stands_while_its_connection_is_lent_and_not_once_restarted() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fake.sock");
        let _accepted = terminal(&path);
        let remote = Remote::connect(&path).unwrap();
        // Its one kept connection out on a call: it answered lately.
        let lent = remote.idle.take().unwrap();
        assert!(remote.standing());
        remote.idle.give(lent);
        // Restarted: another process binds a new socket file at the path.
        fs::remove_file(&path).unwrap();
        let _restarted = terminal(&path);
        assert!(!remote.standing());
    }

    #[test]
    fn a_kept_connection_the_terminal_closed_is_dropped_and_the_call_goes_once_more() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fake.sock");
        let accepted = terminal_closing(&path, true);
        let remote = Remote::connect(&path).unwrap();
        assert_eq!(remote.kept(), 1);
        assert_eq!(remote.server_key().unwrap(), "fake,1");
        assert_eq!(remote.server_key().unwrap(), "fake,1");
        assert_eq!(accepted.load(Ordering::SeqCst), 3);
    }
}
