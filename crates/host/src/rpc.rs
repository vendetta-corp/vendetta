//! A host as its own process: it serves [`Backend`] on a private socket, one
//! JSON line per request and per response, and any process of this user's
//! Muxscope reaches it by a [`Remote`]. A connection lost after a request was
//! written is uncertain: the host may have acted, so nothing here retries.
use crate::{
    Backend, Input, KeyPress, LaunchDestination, LaunchReceipt, Pane, Pin, Root, Scope, Screen,
    Session, TerminalRef, Viewport,
};
use anyhow::{Context, Result, anyhow, bail};
use muxscope_protocol::Uncertain;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};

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
    Press {
        pane: String,
        key: KeyPress,
    },
    AttachCommand {
        location: TerminalRef,
    },
    Placement {
        pid: u32,
        start: String,
    },
}

#[derive(Serialize, Deserialize)]
struct Hello {
    kind: String,
    persistent: bool,
}

/// Where a process keeps the host it started for itself: apart from the hosts
/// [`Remote::discover`] finds, which every process shares. As short as the
/// control socket's path: a socket's path has a tight length limit.
pub fn private_socket(kind: &str) -> Result<PathBuf> {
    let control = muxscope_protocol::socket_path()?;
    let root = control
        .parent()
        .and_then(Path::parent)
        .context("Invalid control socket")?;
    let name = format!("{kind}-{}", std::process::id());
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in name
        .bytes()
        .chain(control.as_os_str().as_encoded_bytes().iter().copied())
    {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    Ok(root.join("private").join(format!("{hash:016x}.sock")))
}

/// The directory host sockets live in, for every state directory of this user.
fn hosts_directory() -> Result<PathBuf> {
    let control = muxscope_protocol::socket_path()?;
    let root = control
        .parent()
        .and_then(Path::parent)
        .context("Invalid control socket")?;
    Ok(root.join("hosts"))
}

/// A shared host's socket: as short as the control socket's path, beside the
/// others of its state directory.
pub fn shared_socket(kind: &str) -> Result<PathBuf> {
    let control = muxscope_protocol::socket_path()?;
    let name = control.file_stem().context("Invalid control socket")?;
    Ok(hosts_directory()?.join(format!("{}-{kind}.sock", name.to_string_lossy())))
}

/// Serve `backend` on this user's socket for its kind until the process ends,
/// where every Muxscope process of this user finds it.
pub fn serve(backend: Arc<dyn Backend>) -> Result<PathBuf> {
    let path = shared_socket(&backend.kind())?;
    serve_at(&path, backend)?;
    Ok(path)
}

/// Serve `backend` at `path`. Each connection runs on its own thread, so a slow
/// popup holds up nothing.
pub fn serve_at(path: &Path, backend: Arc<dyn Backend>) -> Result<()> {
    let directory = path.parent().context("Invalid host socket")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    // One still running answers, and a stale file refuses.
    if UnixStream::connect(path).is_ok() {
        bail!("Another {} host is running", backend.kind());
    }
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path).context("Could not bind the host socket")?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    std::thread::Builder::new()
        .name("host-accept".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let backend = backend.clone();
                let _ = std::thread::Builder::new()
                    .name("host-connection".into())
                    .spawn(move || connection(stream, backend.as_ref()));
            }
        })?;
    Ok(())
}

fn connection(stream: UnixStream, backend: &dyn Backend) -> Result<()> {
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream.take(MAX_LINE));
    let mut line = String::new();
    while {
        line.clear();
        reader.get_mut().set_limit(MAX_LINE);
        reader.read_line(&mut line)? > 0
    } {
        let answer = match serde_json::from_str::<Request>(&line) {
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
        Request::Press { pane, key } => json(backend.press(&pane, &key)?),
        Request::AttachCommand { location } => json(backend.attach_command(&location)?),
        Request::Placement { pid, start } => json(backend.placement(pid, &start)?),
    }
}

/// A host a process starts for itself: the program serves until its stdin
/// closes, which happens when this ends, whichever way.
pub struct Started {
    child: Child,
    remote: Arc<Remote>,
}

impl Started {
    /// Start `program` serving `arguments` at `path`, and wait for it to answer.
    pub fn start(program: &Path, arguments: &[&std::ffi::OsStr], path: &Path) -> Result<Self> {
        let directory = path.parent().context("Invalid host socket")?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let mut child = Command::new(program)
            .args(arguments)
            .arg("--serve")
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // Not in the owner's foreground group: Ctrl+C belongs to the terminal.
            .process_group(0)
            .spawn()
            .with_context(|| format!("Could not start {}", program.display()))?;
        // A busy machine can take seconds to start a process.
        for _ in 0..1000 {
            if let Ok(remote) = Remote::connect(path) {
                return Ok(Self {
                    child,
                    remote: Arc::new(remote),
                });
            }
            if child.try_wait()?.is_some() {
                bail!("{} ended at once", program.display());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
        bail!("{} did not answer", program.display())
    }

    pub fn backend(&self) -> Arc<Remote> {
        self.remote.clone()
    }

    pub fn running(&mut self) -> bool {
        self.child.try_wait().is_ok_and(|status| status.is_none())
    }
}

/// A host in another process.
pub struct Remote {
    path: PathBuf,
    hello: Hello,
}

impl Remote {
    /// The host serving `path`, if it answers.
    pub fn connect(path: &Path) -> Result<Self> {
        let hello = call_at(path, &Request::Hello, TIMEOUT)?;
        Ok(Self {
            path: path.to_owned(),
            hello,
        })
    }

    /// The hosts serving this user's directory. A socket no one answers is a
    /// host that is not running.
    pub fn discover() -> Vec<Self> {
        let (Ok(directory), Ok(control)) = (hosts_directory(), muxscope_protocol::socket_path())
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
        let mut hosts: Vec<_> = entries
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "sock")
            })
            .filter_map(|path| Self::connect(&path).ok())
            .collect();
        hosts.sort_by(|left, right| left.hello.kind.cmp(&right.hello.kind));
        hosts
    }

    fn call<T: DeserializeOwned>(&self, request: &Request) -> Result<T> {
        call_at(&self.path, request, TIMEOUT)
    }
}

fn call_at<T: DeserializeOwned>(path: &Path, request: &Request, timeout: Duration) -> Result<T> {
    // Nothing was sent until the connection stands; refusing here is certain.
    let stream = UnixStream::connect(path).context("The host is not running")?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    let mut writer = stream.try_clone()?;
    writer
        .write_all(&line)
        .map_err(|error| Uncertain(format!("The host may have acted: {error}")))?;
    let mut reader = BufReader::new(stream.take(MAX_LINE));
    let mut answer = String::new();
    let read = reader
        .read_line(&mut answer)
        .map_err(|error| Uncertain(format!("The host may have acted: {error}")))?;
    if read == 0 {
        return Err(Uncertain("The host ended before answering".into()).into());
    }
    let mut answer: Value = serde_json::from_str(&answer).context("Invalid host answer")?;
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

    fn press(&self, pane: &str, key: &KeyPress) -> Result<()> {
        self.call(&Request::Press {
            pane: pane.to_owned(),
            key: key.clone(),
        })
    }

    fn attach_command(&self, location: &TerminalRef) -> Result<Option<Vec<String>>> {
        self.call(&Request::AttachCommand {
            location: location.clone(),
        })
    }

    fn placement(&self, pid: u32, start: &str) -> Result<Option<crate::Placement>> {
        self.call(&Request::Placement {
            pid,
            start: start.to_owned(),
        })
    }
}
