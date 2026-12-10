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
    time::Duration,
};
use vendetta_protocol::Uncertain;

/// A screen or a long paste fits; anything larger is refused.
const MAX_LINE: u64 = 64 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
/// A launch waits on its terminal to answer with the new pane.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Request {
    Hello,
    ServerKey,
    Panes,
    Sessions,
    Capture {
        pane: TerminalRef,
        lines: u32,
    },
    Screen {
        pane: TerminalRef,
        viewer_tty: Option<String>,
    },
    PaneViewers {
        pane: TerminalRef,
    },
    InputRevision {
        server: String,
        pane: String,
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

#[derive(Serialize, Deserialize)]
struct Hello {
    kind: String,
    persistent: bool,
}

/// The directory terminal sockets live in, for every state directory of this user.
fn terminals_directory() -> Result<PathBuf> {
    let control = vendetta_protocol::socket_path()?;
    let root = control
        .parent()
        .and_then(Path::parent)
        .context("Invalid control socket")?;
    Ok(root.join("terminals"))
}

/// A shared terminal's socket: as short as the control socket's path, beside the
/// others of its state directory.
pub fn shared_socket(kind: &str) -> Result<PathBuf> {
    let control = vendetta_protocol::socket_path()?;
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
                Err(error) => serde_json::json!({"error": format!("{error:#}")}),
            },
            Ok(request) => match answer(backend, request) {
                Ok(value) => serde_json::json!({"ok": value}),
                Err(error) => serde_json::json!({"error": format!("{error:#}")}),
            },
            Err(error) => serde_json::json!({"error": format!("Invalid request: {error}")}),
        };
        let mut text = serde_json::to_vec(&answer)?;
        text.push(b'\n');
        writer.write_all(&text)?;
    }
    Ok(())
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
        Request::Sessions => json(backend.sessions()?),
        Request::Capture { pane, lines } => json(backend.capture(&pane, lines)?),
        Request::Screen { pane, viewer_tty } => json(backend.screen(&pane, viewer_tty.as_deref())?),
        Request::PaneViewers { pane } => json(backend.pane_viewers(&pane)?),
        Request::InputRevision { server, pane } => json(backend.input_revision(&server, &pane)?),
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
}

impl Remote {
    /// The terminal serving `path`, if it answers.
    pub fn connect(path: &Path) -> Result<Self> {
        let hello = call_at(path, &Request::Hello, TIMEOUT)?;
        Ok(Self {
            path: path.to_owned(),
            hello,
        })
    }

    /// The terminals serving this user's directory. A socket no one answers is a
    /// terminal that is not running.
    pub fn discover() -> Vec<Self> {
        let (Ok(directory), Ok(control)) =
            (terminals_directory(), vendetta_protocol::socket_path())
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
        let mut terminals: Vec<_> = entries
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "sock")
            })
            .filter_map(|path| Self::connect(&path).ok())
            .collect();
        terminals.sort_by(|left, right| left.hello.kind.cmp(&right.hello.kind));
        terminals
    }

    fn call<T: DeserializeOwned>(&self, request: &Request) -> Result<T> {
        call_at(&self.path, request, TIMEOUT)
    }
}

fn call_at<T: DeserializeOwned>(path: &Path, request: &Request, timeout: Duration) -> Result<T> {
    // Nothing was sent until the connection stands; refusing here is certain.
    let stream = UnixStream::connect(path).context("The terminal is not running")?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    let mut writer = stream.try_clone()?;
    writer
        .write_all(&line)
        .map_err(|error| Uncertain(format!("The terminal may have acted: {error}")))?;
    let mut reader = BufReader::new(stream.take(MAX_LINE));
    let mut answer = String::new();
    let read = reader
        .read_line(&mut answer)
        .map_err(|error| Uncertain(format!("The terminal may have acted: {error}")))?;
    if read == 0 {
        return Err(Uncertain("The terminal ended before answering".into()).into());
    }
    let mut answer: Value = serde_json::from_str(&answer).context("Invalid terminal answer")?;
    if let Some(error) = answer.get("error").and_then(Value::as_str) {
        return Err(anyhow!("{error}"));
    }
    Ok(serde_json::from_value(answer["ok"].take())?)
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

    fn pane_viewers(&self, pane: &TerminalRef) -> Result<String> {
        self.call(&Request::PaneViewers { pane: pane.clone() })
    }

    fn input_revision(&self, server: &str, pane: &str) -> Result<String> {
        self.call(&Request::InputRevision {
            server: server.to_owned(),
            pane: pane.to_owned(),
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
        call_at(
            &self.path,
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
        call_at(
            &self.path,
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
        call_at(
            &self.path,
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
