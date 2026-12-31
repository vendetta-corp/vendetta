//! The tmux terminal Vendetta shows agents in: the pane tree, navigation, screen
//! capture, typed input pinned to a pane's exact process, and the native
//! panes Vendetta launches into each project's Agents window. It knows
//! nothing about agents; a pane carries whatever its caller places in it.
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::{
    borrow::Cow,
    collections::HashMap,
    io::Read,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::{LazyLock, Mutex, PoisonError, mpsc},
    time::{Duration, Instant},
};
use vendetta_protocol_rt::process::process_start;

mod backend;
pub mod input;
mod managed;

pub use managed::queue;
pub use vendetta_protocol_rt::process::server_identity;
pub use vendetta_terminal::canonical_socket;

pub use vendetta_terminal::{
    LaunchDestination, LaunchReceipt, Pane, PaneProcess, Root, Screen, Session, TerminalRef,
    is_shell, server_namespace, server_parts, validate_session,
};

/// The longest a tmux command may take before it is killed; a server that
/// does not answer by then is wedged.
pub const CALL: Duration = Duration::from_secs(10);

/// What `command` printed, with no input; past `limit` it is killed.
fn bounded(mut command: Command, limit: Duration) -> Result<Output> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Could not run tmux")?;
    let (stdout, stderr) = (
        child.stdout.take().context("No tmux output")?,
        child.stderr.take().context("No tmux errors")?,
    );
    // Both pipes close when tmux exits; the readers say so.
    let (done, finished) = mpsc::channel();
    let reader = |mut pipe: Box<dyn Read + Send>, done: mpsc::Sender<()>| {
        vendetta_instance::spawn(move || {
            let mut text = Vec::new();
            let _ = pipe.read_to_end(&mut text);
            let _ = done.send(());
            text
        })
    };
    let out = reader(Box::new(stdout), done.clone());
    let err = reader(Box::new(stderr), done);
    let deadline = Instant::now() + limit;
    for _ in 0..2 {
        let left = deadline.saturating_duration_since(Instant::now());
        if finished.recv_timeout(left).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            bail!("tmux did not answer within {} seconds", limit.as_secs());
        }
    }
    let status = child.wait()?;
    Ok(Output {
        status,
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

/// tmux ran, exited and refused, in its own words: not a tmux that could not be
/// started, did not answer, was killed or said nothing.
#[derive(Debug)]
pub struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// Runs one command queue with the client `command`, waiting `limit` at most; `None`
/// waits for as long as it runs, as a popup does until the owner closes it.
fn call_within(mut command: Command, args: &[&str], limit: Option<Duration>) -> Result<String> {
    command.args(args);
    let output = match limit {
        Some(limit) => bounded(command, limit)?,
        None => command.stdin(Stdio::null()).output()?,
    };
    if !output.status.success() {
        return Err(failure(args, &output));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// What the tmux command `args` that did not succeed comes to. Lines
/// `source-file` cannot parse are named on stdout; any other command's stdout
/// may be a pane's text, which no error repeats.
fn failure(args: &[&str], output: &Output) -> anyhow::Error {
    let mut said = String::from_utf8_lossy(&output.stderr);
    if said.trim().is_empty() && args.first() == Some(&"source-file") {
        said = String::from_utf8_lossy(&output.stdout);
    }
    let said = said.trim();
    match (output.status.code(), said) {
        (_, "") => anyhow!("tmux ended with {} and said nothing", output.status),
        (None, said) => anyhow!("tmux ended with {}: {said}", output.status),
        (Some(_), said) => Refused(said.to_owned()).into(),
    }
}

/// A window's name as a format, its tabs spaces: tmux 3.5 lets a new
/// window's name hold them, and fields are tab-separated.
pub const WINDOW_NAME: &str = "s/\t/ /:window_name";

/// Each socket's server identity, with the PID and start of the process it
/// names, so asking again while that process serves needs no tmux launch.
type Serving = (u32, String);
vendetta_instance::instance_local! {
    static IDENTITIES: LazyLock<Mutex<HashMap<PathBuf, (Serving, String)>>> =
        LazyLock::new(Mutex::default);
}

/// Each socket's panes' input marks as the last listing read them, and when: the scan that
/// listed the panes asks for them next, with no launch of its own.
type Marks = HashMap<PathBuf, (std::time::Instant, String)>;
vendetta_instance::instance_local! {
    static MARKS: LazyLock<Mutex<Marks>> = LazyLock::new(Mutex::default);
}
/// How long a listing's marks answer for the panes.
const MARKED: std::time::Duration = std::time::Duration::from_millis(500);

#[derive(Clone)]
pub struct Tmux {
    pub socket: PathBuf,
}

fn literal_format_arg(value: &str) -> std::borrow::Cow<'_, str> {
    if !value.contains('#') && !value.ends_with(';') {
        return value.into();
    }
    let mut escaped = value.replace('#', "##");
    // tmux's argv parser consumes a trailing semicolon before format expansion.
    if escaped.ends_with(';') {
        escaped.insert(escaped.len() - 1, '\\');
    }
    escaped.into()
}

/// Where a hook's process runs: its project, tab, and, when its pane's root
/// is exactly that process, whether Vendetta launched it.
pub struct HookPane {
    pub project: String,
    pub tab: String,
    pub managed: Option<bool>,
}

impl Tmux {
    /// The live server a location names; refused once that lifetime has ended.
    pub fn at(location: &TerminalRef) -> Result<Self> {
        let (socket, _, start, boot) =
            server_parts(&location.server).context("Missing exact physical server identity")?;
        ensure!(
            !start.is_empty() && boot.is_some(),
            "Incomplete physical server lifetime"
        );
        let tmux = Tmux {
            socket: PathBuf::from(socket),
        };
        ensure!(
            tmux.server_running()? && tmux.server_key()? == location.server,
            "Physical terminal server changed"
        );
        Ok(tmux)
    }

    pub fn new(socket: Option<PathBuf>) -> Result<Self> {
        // Inside tmux, the client's own server; elsewhere tmux's default,
        // which need not be running.
        let socket = socket
            .or_else(|| {
                let tmux = vendetta_instance::var("TMUX").ok()?;
                let socket = tmux.rsplitn(3, ',').nth(2)?;
                (!socket.is_empty()).then(|| PathBuf::from(socket))
            })
            .unwrap_or_else(vendetta_protocol_rt::default_tmux_socket);
        let socket = canonical_socket(&socket)?;
        Ok(Self { socket })
    }

    pub fn server_key(&self) -> Result<String> {
        let Some(stream) = self.connect()? else {
            return Ok(canonical_socket(&self.socket)?
                .to_str()
                .context("Non-UTF8 socket")?
                .to_owned());
        };
        // The process listening on the socket is the server. While that same
        // process, by PID and start, serves it, the identity it printed stands.
        let serving = vendetta_protocol_rt::process::peer(&stream)
            .ok()
            .map(|(pid, _)| (pid, process_start(pid)))
            .filter(|(_, start)| !start.is_empty());
        drop(stream);
        let known = || IDENTITIES.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(serving) = &serving
            && let Some((held, key)) = known().get(&self.socket)
            && held == serving
        {
            return Ok(key.clone());
        }
        let raw = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
        let key = server_identity(raw.trim());
        let parts = server_parts(&key).context("Missing server lifetime")?;
        let mut known = known();
        match serving {
            Some(serving) if serving.0 == parts.1 && serving.1 == parts.2 => {
                known.insert(self.socket.clone(), (serving, key.clone()));
            }
            _ => {
                known.remove(&self.socket);
            }
        }
        Ok(key)
    }

    /// tmux leaves its socket inode behind after a clean server shutdown.
    /// Only a missing/refused connection establishes absence; other errors fail closed.
    pub fn server_running(&self) -> Result<bool> {
        Ok(self.connect()?.is_some())
    }

    /// A connection to the server, or `None` when none listens.
    fn connect(&self) -> Result<Option<std::os::unix::net::UnixStream>> {
        match std::os::unix::net::UnixStream::connect(&self.socket) {
            Ok(stream) => Ok(Some(stream)),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error).context("Cannot establish tmux server availability"),
        }
    }

    /// The socket's folder, made private (0700) when it does not exist yet:
    /// tmux given `-S` creates the socket but not its folder, which is
    /// missing for a user whose tmux has never run. A folder made here must
    /// be a real one of this user's, private, never a link or another's.
    pub fn prepare_socket_folder(&self) -> Result<()> {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt};
        let folder = self.socket.parent().context("Missing socket folder")?;
        match std::fs::DirBuilder::new().mode(0o700).create(folder) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
            Err(error) => {
                return Err(error).with_context(|| format!("Cannot create {}", folder.display()));
            }
        }
        let metadata = std::fs::symlink_metadata(folder)
            .with_context(|| format!("Cannot inspect {}", folder.display()))?;
        ensure!(
            metadata.file_type().is_dir()
                && metadata.uid() == vendetta_protocol_rt::process::uid()
                && metadata.mode() & 0o077 == 0,
            "{} is not this user's private folder",
            folder.display()
        );
        Ok(())
    }

    /// A tmux client. What it prints separates fields with tabs: tmux 3.5
    /// prints other control characters escaped, and keeps tabs out of titles
    /// and session names. A path may hold one, so it comes last and is split
    /// off with a limit; window names have theirs replaced ([`WINDOW_NAME`]).
    /// `-u` keeps the output UTF-8, where tmux would otherwise sanitize it.
    pub fn command(&self) -> Command {
        let mut cmd = vendetta_instance::command("tmux");
        cmd.args(["-u", "-S"]).arg(&self.socket);
        cmd
    }

    /// As [`Self::command`], for what may start the server: in a scope of its
    /// own, not in the worker's service. tmux makes each pane's scope part of the
    /// unit its server runs in, so stopping that service would end the panes.
    fn starting_command(&self) -> Command {
        vendetta_instance::own_scope(self.command(), "tmux")
    }

    /// The server at exactly `socket`, as the worker names it to its plugins.
    pub fn exact(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
        }
    }

    /// Run one command queue, killed if tmux has not answered within [`CALL`].
    /// What tmux itself said no to is [`Refused`].
    pub fn call(&self, args: &[&str]) -> Result<String> {
        call_within(self.command(), args, Some(CALL))
    }

    /// Pane `pane`'s input revision, which changes whenever someone types
    /// into it, and the clients showing `shown` with their last input, from
    /// one tmux process. A client sees all panes of an unzoomed window, or only
    /// its zoomed pane; window IDs also cover a window linked into a different
    /// project session.
    pub fn input_activity(&self, server: &str, pane: &str, shown: &TerminalRef) -> Result<String> {
        let (socket, _, start, boot) =
            server_parts(server).context("Missing exact physical server identity")?;
        ensure!(
            !start.is_empty() && boot.is_some(),
            "Incomplete physical server lifetime"
        );
        ensure!(shown.server == server, "Terminal server changed");
        let (_, window, shown_pane) = vendetta_terminal::split_target(&shown.target)?;
        let (window, shown_pane) = window.zip(shown_pane).context("Invalid pane target")?;
        let tmux = Tmux {
            socket: PathBuf::from(socket),
        };
        let answer = tmux.on_server(
            server,
            &[
                "display-message",
                "-p",
                "-t",
                pane,
                "#{@vendetta_input_revision}",
                ";",
                "list-clients",
                "-F",
                "#{client_name}\t#{client_activity}\t#{window_id}\t#{window_zoomed_flag}\t#{pane_id}",
            ],
        )?;
        let (revision, clients) = answer
            .split_once('\n')
            .context("Missing tmux input revision")?;
        let viewers = viewers_in_clients(clients, window, shown_pane)?;
        Ok(format!("{};{viewers}", revision.trim()))
    }

    /// `args` run on exactly the server `server` names. One command queue
    /// runs on one server: the identity it prints first is the server that
    /// ran the rest, with no launch before or after to check it.
    fn on_server(&self, server: &str, args: &[&str]) -> Result<String> {
        let mut queue = vec!["display-message", "-p", "#{socket_path},#{pid}", ";"];
        queue.extend_from_slice(args);
        let raw = self.call(&queue)?;
        let (identity, rest) = raw
            .split_once('\n')
            .context("Missing tmux server identity")?;
        ensure!(
            server_identity(identity.trim()) == server,
            "Terminal server changed"
        );
        Ok(rest.to_owned())
    }

    pub fn panes<A>(&self) -> Result<Vec<Pane<A>>> {
        if self.server_running()? {
            self.raw_panes()
        } else {
            Ok(Vec::new())
        }
    }

    pub fn raw_panes<A>(&self) -> Result<Vec<Pane<A>>> {
        // Fields are tab-separated (see `command`); the path, last, may hold tabs.
        let format = [
            "session_id",
            "session_name",
            "session_attached",
            "session_activity",
            "window_id",
            "window_index",
            WINDOW_NAME,
            "window_active",
            "pane_id",
            "pane_index",
            "pane_active",
            "pane_pid",
            "pane_current_command",
            "pane_dead",
            "pane_title",
            "@vendetta_agents",
            "@vendetta_launch",
            "@vendetta_input_revision",
            "pane_current_path",
        ]
        .map(|s| format!("#{{{s}}}"))
        .join("\t");
        // A user server may intentionally survive its last session.
        // Guard enumeration in the same queue without suppressing other errors.
        // One queue runs on one server: the identity it prints first is the
        // server that listed the panes, with no second launch to check it.
        let listed = std::time::Instant::now();
        let raw = self.call(&[
            "display-message",
            "-p",
            "#{socket_path},#{pid}",
            ";",
            "if-shell",
            "-F",
            "#{session_id}",
            &queue(&["list-panes", "-a", "-F", &format]),
        ])?;
        let (identity, raw) = raw
            .split_once('\n')
            .context("Missing tmux server identity")?;
        let server = server_identity(identity.trim());
        ensure!(server_parts(&server).is_some(), "Missing server lifetime");
        let mut panes = Vec::new();
        let mut marks = String::new();
        for line in raw.lines() {
            let mut fields: Vec<_> = line.splitn(19, '\t').collect();
            ensure!(fields.len() == 19, "Invalid physical pane record");
            marks.push_str(&mark(fields[8], fields.remove(17)));
            let mut pane = parse_pane_fields(&fields)?;
            pane.server = server.clone();
            panes.push(pane);
        }
        MARKS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(self.socket.clone(), (listed, marks));
        Ok(panes)
    }

    pub fn screen(&self, pane: &str, viewer_tty: Option<&str>) -> Result<Screen> {
        // One tmux command queue keeps metadata and screen capture together and
        // avoids a second process launch on every preview frame.
        let capture = self.call(&[
            "display-message",
            "-p",
            "-t",
            pane,
            "#{pane_width}\t#{pane_height}\t#{cursor_x}\t#{cursor_y}\t#{cursor_flag}\t#{pane_tty}\t#{pane_title}",
            ";",
            "capture-pane",
            "-e",
            "-N",
            "-p",
            "-t",
            pane,
        ])?;
        let (metadata, text) = capture
            .split_once('\n')
            .context("Missing tmux preview metadata")?;
        let fields: Vec<_> = metadata.splitn(7, '\t').collect();
        anyhow::ensure!(fields.len() == 7, "Invalid tmux preview metadata");
        if viewer_tty == Some(fields[5]) {
            bail!(
                "This pane is running Vendetta.\nSelect another session, tab, or pane to preview it."
            );
        }
        Ok(Screen {
            text: text.to_owned(),
            width: fields[0].parse()?,
            height: fields[1].parse()?,
            cursor_x: fields[2].parse()?,
            cursor_y: fields[3].parse()?,
            cursor_visible: fields[4] == "1",
            title: Some(fields[6].to_owned()),
        })
    }

    pub fn jump(&self, client: Option<&str>, target: &str) -> Result<()> {
        let mut args = vec!["switch-client"];
        if let Some(client) = client {
            args.extend(["-c", client]);
        }
        args.extend(["-t", target]);
        self.call(&args)?;
        Ok(())
    }

    /// The client process `pid` runs under: named explicitly, or the only one
    /// viewing the pane its environment names.
    pub fn navigation_client<'a>(
        &self,
        client: Option<&'a str>,
        pid: u32,
    ) -> Result<Option<Cow<'a, str>>> {
        if let Some(client) = client {
            return Ok(Some(Cow::Borrowed(client)));
        }
        let Some((environment, pane)) = pane_environment(pid) else {
            return Ok(None);
        };
        let socket = environment
            .rsplit_once(',')
            .and_then(|(prefix, _)| prefix.rsplit_once(','))
            .map(|(socket, _)| socket)
            .context("Invalid originating tmux context; pass --client")?;
        ensure!(
            Self::new(Some(socket.into()))?.socket == self.socket,
            "Originating tmux server differs; pass --client instead of nesting an attachment"
        );
        let pane = pane.context("Missing originating pane; pass --client")?;
        ensure!(!pane.is_empty(), "Missing originating pane; pass --client");
        let clients = self.call(&["list-clients", "-F", "#{client_name}\t#{pane_id}"])?;
        let mut matches = clients.lines().filter_map(|line| {
            let (name, current) = line.split_once('\t')?;
            (current == pane && !name.is_empty()).then_some(name)
        });
        let client = matches
            .next()
            .context("No client is viewing the originating pane; pass --client")?;
        ensure!(
            matches.next().is_none(),
            "Multiple clients are viewing the originating pane; pass --client"
        );
        Ok(Some(Cow::Owned(client.to_owned())))
    }

    /// Make `location` what `client` shows; with none, what an attaching
    /// client will.
    pub fn open(&self, client: Option<&str>, location: &TerminalRef) -> Result<()> {
        let physical = Self::at(location)?;
        let pane = physical
            .raw_panes::<()>()?
            .into_iter()
            .find(|pane| pane.location() == *location);
        ensure!(
            self.server_key()? == location.server,
            "Foreign terminal server"
        );
        if pane.is_some_and(|pane| pane.managed_project.is_some()) {
            if let Some(client) = client {
                let clients = self.call(&["list-clients", "-F", "#{client_name}"])?;
                ensure!(
                    clients.lines().any(|name| name == client),
                    "Originating client disappeared"
                );
            }
            // Preserve zoom while changing the selected native pane, then
            // establish zoom only if this window was not already zoomed.
            self.call(&[
                "select-pane",
                "-Z",
                "-t",
                &location.target,
                ";",
                "if-shell",
                "-F",
                "-t",
                &location.target,
                "#{!=:#{window_zoomed_flag},1}",
                &queue(&["resize-pane", "-Z", "-t", &location.target]),
            ])?;
        }
        if client.is_some() {
            self.jump(client, &location.target)?;
        }
        Ok(())
    }

    /// Make the pane at `location` what `client` shows, with its window zoomed
    /// on it or unzoomed, every pane laid out and it active.
    pub fn zoom(&self, client: Option<&str>, location: &TerminalRef, zoomed: bool) -> Result<()> {
        let physical = Self::at(location)?;
        let (_, window, pane) = vendetta_terminal::split_target(&location.target)?;
        let pane = window.and(pane).context("Name a pane to zoom")?;
        ensure!(exact_id(pane, '%'), "Name a pane by its ID, such as %12");
        ensure!(
            physical
                .raw_panes::<()>()?
                .iter()
                .any(|found| found.location() == *location),
            "That pane has closed"
        );
        ensure!(
            self.server_key()? == location.server,
            "Foreign terminal server"
        );
        if let Some(client) = client {
            let clients = self.call(&["list-clients", "-F", "#{client_name}"])?;
            ensure!(
                clients.lines().any(|name| name == client),
                "Originating client disappeared"
            );
        }
        // select-pane -Z keeps a zoomed window zoomed; the flag then decides.
        let (flag, toggle) = if zoomed {
            ("#{!=:#{window_zoomed_flag},1}", "zoom")
        } else {
            ("#{window_zoomed_flag}", "unzoom")
        };
        self.call(&[
            "select-pane",
            "-Z",
            "-t",
            pane,
            ";",
            "if-shell",
            "-F",
            "-t",
            pane,
            flag,
            &queue(&["resize-pane", "-Z", "-t", pane]),
        ])
        .with_context(|| format!("Could not {toggle} {pane}"))?;
        if client.is_some() {
            self.jump(client, &location.target)?;
        }
        Ok(())
    }

    /// Size an agent pane to `width`×`height` for a preview: its owned Agents
    /// window zoomed on it and sized so, never a window another client shows or
    /// one whose size is set by hand. A window no client shows keeps that size
    /// until a client shows it again, which sizes it to that client as ever.
    /// One only `viewport`, the chooser's own client, shows keeps it until
    /// [`Tmux::unfit`], which puts back what this recorded first (owner,
    /// 2026-12-06).
    pub fn fit(
        &self,
        viewport: Option<&str>,
        location: &TerminalRef,
        width: u16,
        height: u16,
    ) -> Result<()> {
        ensure!(
            (FIT_MIN.0..=FIT_MAX).contains(&width) && (FIT_MIN.1..=FIT_MAX).contains(&height),
            "Preview size out of range"
        );
        let (_, window, pane) = vendetta_terminal::split_target(&location.target)?;
        let (window, pane) = window.zip(pane).context("Name a pane to fit")?;
        ensure!(
            exact_id(window, '@') && exact_id(pane, '%'),
            "Name a pane by its window and pane IDs"
        );
        let physical = Self::at(location)?;
        let state = physical.call(&[
            "display-message",
            "-p",
            "-t",
            pane,
            "#{window_id}\t#{@vendetta_agents}\t#{window_zoomed_flag}\t#{pane_active}\t#{pane_width}\t#{pane_height}\t#{@vendetta_fit_restore}",
            ";",
            "display-message",
            "-p",
            "-t",
            window,
            "active\t#{pane_id}\t#{window_zoomed_flag}",
            ";",
            "show-options",
            "-wq",
            "-t",
            pane,
            "window-size",
            ";",
            "list-clients",
            "-F",
            "client\t#{window_id}\t#{client_name}",
        ])?;
        let mut lines = state.lines();
        let fields: Vec<&str> = lines.next().unwrap_or_default().split('\t').collect();
        let [
            found,
            owner,
            zoomed,
            active,
            pane_width,
            pane_height,
            restore,
        ] = fields[..]
        else {
            bail!("Unreadable pane state");
        };
        let mut manual = false;
        let mut by_viewport = false;
        let mut by_another = false;
        let mut was = None;
        for line in lines {
            match line.split('\t').collect::<Vec<_>>()[..] {
                ["client", id, name] if id == window => {
                    if viewport == Some(name) {
                        by_viewport = true;
                    } else {
                        by_another = true;
                    }
                }
                ["client", ..] => {}
                ["active", id, zoomed] => was = Some(format!("{id} {zoomed}")),
                _ => manual |= line.starts_with("window-size"),
            }
        }
        // A size this held for the chooser is its own, not one set by hand.
        let held = !restore.is_empty();
        if found != window || !managed::valid_owner(owner) || (manual && !held) || by_another {
            return Ok(());
        }
        if zoomed == "1"
            && active == "1"
            && pane_width == width.to_string()
            && pane_height == height.to_string()
        {
            return Ok(());
        }
        let (width, height) = (width.to_string(), height.to_string());
        let mut args = vec![
            "select-pane",
            "-Z",
            "-t",
            pane,
            ";",
            "if-shell",
            "-F",
            "-t",
            pane,
            "#{!=:#{window_zoomed_flag},1}",
        ];
        let zoom = queue(&["resize-pane", "-Z", "-t", pane]);
        args.push(&zoom);
        args.extend([
            ";",
            "resize-window",
            "-t",
            window,
            "-x",
            &width,
            "-y",
            &height,
        ]);
        let was = was.unwrap_or_default();
        if by_viewport {
            // Held while the chooser shows it; what to put back, recorded once.
            if !held {
                args.extend([
                    ";",
                    "set-option",
                    "-w",
                    "-t",
                    window,
                    "@vendetta_fit_restore",
                    &was,
                ]);
            }
        } else {
            // resize-window leaves the size set by hand; a client showing the
            // window again sizes it as before.
            args.extend([";", "set-option", "-wu", "-t", window, "window-size"]);
        }
        physical.call(&args)?;
        Ok(())
    }

    /// Puts back a window [`Tmux::fit`] held for the chooser's own client: sized
    /// to its clients again and, with `rezoom`, zoomed on the pane it was zoomed
    /// on, or unzoomed as it was. A window it never held is left as it is.
    pub fn unfit(&self, location: &TerminalRef, rezoom: bool) -> Result<()> {
        let (_, window, _) = vendetta_terminal::split_target(&location.target)?;
        let window = window.context("Name a window to put back")?;
        ensure!(exact_id(window, '@'), "Name a window by its ID");
        let physical = Self::at(location)?;
        let restore = physical.call(&[
            "show-options",
            "-wqv",
            "-t",
            window,
            "@vendetta_fit_restore",
        ])?;
        let restore = restore.trim();
        if restore.is_empty() {
            return Ok(());
        }
        let mut args = vec![
            "set-option",
            "-wu",
            "-t",
            window,
            "@vendetta_fit_restore",
            ";",
            "set-option",
            "-wu",
            "-t",
            window,
            "window-size",
        ];
        let (pane, zoomed) = restore.split_once(' ').unwrap_or((restore, "0"));
        let unzoom;
        if rezoom && exact_id(pane, '%') {
            // select-pane -Z keeps the zoom, now on that pane; unzoomed before, it goes.
            args.extend([";", "select-pane", "-Z", "-t", pane]);
            if zoomed != "1" {
                unzoom = queue(&["resize-pane", "-Z", "-t", pane]);
                args.extend([
                    ";",
                    "if-shell",
                    "-F",
                    "-t",
                    pane,
                    "#{window_zoomed_flag}",
                    &unzoom,
                ]);
            }
        }
        physical.call(&args)?;
        Ok(())
    }

    pub fn create_session(&self, name: &str, cwd: &str) -> Result<TerminalRef> {
        validate_session(name, cwd)?;
        self.prepare_socket_folder()?;
        let command = if self.server_running()? {
            self.command()
        } else {
            self.starting_command()
        };
        // Creation rejects duplicate names atomically; never attach to or reuse
        // an existing project as a fallback. Capture identity in the same queue.
        let args = [
            "new-session",
            "-d",
            "-P",
            "-F",
            "#{socket_path},#{pid}\t#{session_id}",
            "-s",
            &literal_format_arg(name),
            "-c",
            &literal_format_arg(cwd),
        ];
        let receipt = call_within(command, &args, Some(CALL))?;
        let (server, target) = receipt
            .trim_end()
            .split_once('\t')
            .context("Missing new session receipt; inspect tmux before retrying")?;
        ensure!(
            exact_id(target, '$'),
            "Invalid new session receipt; inspect tmux before retrying"
        );
        let location = TerminalRef::new(server_identity(server), target.to_owned());
        Self::at(&location)?;
        Ok(location)
    }

    /// The project a destination names, checked against the live server.
    pub fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String> {
        match destination {
            LaunchDestination::New { name } => {
                ensure!(
                    !name.is_empty() && !name.chars().any(char::is_control) && !name.contains(':'),
                    "Invalid project session name"
                );
                Ok((*name).to_owned())
            }
            LaunchDestination::Existing { server, session_id } => {
                ensure!(exact_id(session_id, '$'), "Invalid exact tmux session ID");
                let current = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
                ensure!(
                    server_identity(current.trim()) == *server,
                    "Selected tmux server changed; refresh session discovery"
                );
                let panes = self.panes::<()>()?;
                let mut selected = panes
                    .iter()
                    .filter(|pane| pane.server == *server && pane.session == *session_id);
                let first = selected
                    .next()
                    .context("Selected tmux session disappeared; refresh session discovery")?;
                let project = first.project();
                ensure!(
                    selected.all(|pane| pane.project() == project),
                    "Selected session changed during discovery"
                );
                Ok(project.to_owned())
            }
        }
    }

    /// The live process the pane at `location` was started with.
    pub fn root(&self, location: &TerminalRef) -> Result<Root> {
        let physical = Self::at(location)?;
        let server = location.server.clone();
        let panes = physical.raw_panes::<()>()?;
        let pane = panes
            .iter()
            .find(|pane| !pane.dead && pane.location() == *location)
            .context("Master launch target disappeared; startup is uncertain")?;
        let pane_start = process_start(pane.pid);
        ensure!(
            !server.is_empty() && !pane_start.is_empty(),
            "Master pane process identity unavailable"
        );
        Ok(Root {
            target: location.target.clone(),
            server,
            pane_pid: pane.pid,
            pane_start,
        })
    }

    /// Start `command` in a fresh native pane of the destination's project.
    /// Nothing else is checked or recorded; the caller holds any fences.
    pub fn place(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        let project = self.launch_project(&destination)?;
        managed::launch(self, cwd, &project, &destination, command)
    }

    /// Run `command` in a popup over `client`.
    pub fn popup(&self, client: &str, title: &str, command: &[&str]) -> Result<()> {
        // Multiple command arguments tell tmux to exec directly, avoiding the
        // user's default-shell startup scripts and shell argument interpolation.
        let mut args = vec![
            "display-popup",
            "-c",
            client,
            "-E",
            "-w",
            "95%",
            "-h",
            "95%",
            "-T",
            title,
            "--",
        ];
        args.extend_from_slice(command);
        call_within(self.command(), &args, None)?;
        Ok(())
    }

    /// Project sessions, with the server lifetime they were read in.
    pub fn sessions(&self) -> Result<(String, Vec<Session>)> {
        if !self.server_running()? {
            return Ok((self.server_key()?, Vec::new()));
        }
        let rows = self.call(&[
            "list-sessions",
            "-F",
            "#{session_id}\t#{session_name}\t#{session_attached}\t#{session_activity}\t#{session_path}",
        ])?;
        let current = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
        let mut sessions = Vec::new();
        for row in rows.lines() {
            let fields: Vec<_> = row.splitn(5, '\t').collect();
            ensure!(
                fields.len() == 5
                    && fields[0].strip_prefix('$').is_some_and(|id| {
                        !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
                    }),
                "Invalid tmux session discovery record"
            );
            sessions.push(Session {
                server: String::new(),
                id: fields[0].to_owned(),
                name: fields[1].to_owned(),
                attached_clients: fields[2].parse()?,
                activity: fields[3].parse()?,
                cwd: fields[4].to_owned(),
            });
        }
        let server = server_identity(current.trim());
        for session in &mut sessions {
            session.server.clone_from(&server);
        }
        Ok((server, sessions))
    }

    /// The last `lines` lines of a pane's screen and scrollback.
    pub fn capture(&self, pane: &TerminalRef, lines: u32) -> Result<String> {
        Self::at(pane)?.call(&[
            "capture-pane",
            "-p",
            "-J",
            "-t",
            pane.pane().unwrap_or(&pane.target),
            "-S",
            &format!("-{lines}"),
        ])
    }

    /// Every pane's input revision.
    /// Every pane's input mark, at most [`MARKED`] old.
    pub fn input_revisions(&self) -> String {
        if let Some((at, marks)) = MARKS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&self.socket)
            && at.elapsed() < MARKED
        {
            return marks.clone();
        }
        self.call(&[
            "list-panes",
            "-a",
            "-F",
            "#{pane_id}\t#{@vendetta_input_revision}",
        ])
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(pane, revision)| mark(pane, revision))
        .collect()
    }
}

fn mark(pane: &str, revision: &str) -> String {
    format!("{pane} {revision}\n")
}

/// Each client showing the pane with its last input time, sorted. An attached
/// terminal counts as activity only when someone uses it.
fn viewers_in_clients(clients: &str, window: &str, pane: &str) -> Result<String> {
    let mut viewers = Vec::new();
    for client in clients.lines() {
        let mut fields = client.split('\t');
        let (
            Some(name),
            Some(activity),
            Some(active_window),
            Some(zoomed),
            Some(active_pane),
            None,
        ) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        )
        else {
            bail!("Invalid client visibility record");
        };
        ensure!(
            !name.is_empty()
                && name.len() <= 512
                && !name.contains(char::is_whitespace)
                && !activity.is_empty()
                && activity.bytes().all(|byte| byte.is_ascii_digit())
                && exact_id(active_window, '@')
                && matches!(zoomed, "0" | "1")
                && exact_id(active_pane, '%'),
            "Invalid client visibility record"
        );
        if active_window == window && (zoomed == "0" || active_pane == pane) {
            viewers.push(format!("{name} {activity}"));
        }
    }
    viewers.sort();
    // On one line: an activity key holds no control character.
    Ok(viewers.join(" "))
}

/// `TMUX` and `TMUX_PANE` in the environment of process `pid`.
pub(crate) fn pane_environment(pid: u32) -> Option<(String, Option<String>)> {
    let environment = vendetta_protocol_rt::process::environment(pid)?;
    let variable = |name: &[u8]| {
        environment.split(|byte| *byte == 0).find_map(|entry| {
            let value = entry.strip_prefix(name)?.strip_prefix(b"=")?;
            Some(String::from_utf8_lossy(value).into_owned())
        })
    };
    Some((variable(b"TMUX")?, variable(b"TMUX_PANE")))
}

/// A tmux ID such as `$1`, `@2`, or `%3`.
/// The smallest and largest size [`Tmux::fit`] gives a pane.
const FIT_MIN: (u16, u16) = (20, 5);
const FIT_MAX: u16 = 1000;

pub fn exact_id(value: &str, prefix: char) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The tmux pane process `pid` runs in: server, session, and pane; by its
/// `terminal` variables as its hook ran, when given.
pub fn hook_placement(pid: u32, terminal: &[String]) -> Option<(String, String, String)> {
    use vendetta_protocol_rt::process::variable;
    let (tmux, pane) = if terminal.is_empty() {
        pane_environment(pid)?
    } else {
        (
            variable(terminal, "TMUX")?.to_owned(),
            variable(terminal, "TMUX_PANE").map(str::to_owned),
        )
    };
    let pane = pane?;
    let (server, session) = tmux.rsplit_once(',')?;
    let server = server_identity(server);
    (!server.is_empty()).then(|| (server, format!("${session}"), pane))
}

/// The project, tab, and managed ownership of a hook's exact pane, whose root
/// process is `pid` started at `start`.
pub fn hook_pane(
    server: &str,
    session: &str,
    pane: &str,
    pid: u32,
    start: &str,
) -> Option<HookPane> {
    let (socket, ..) = server_parts(server)?;
    let tmux = Tmux {
        socket: socket.into(),
    };
    let target = format!("{session}:.{pane}");
    let location = tmux
        .call(&[
            "display-message",
            "-p",
            "-t",
            &target,
            &format!("#{{session_id}}\t#{{pane_id}}\t#{{session_name}}\t#{{window_index}}: #{{{WINDOW_NAME}}}\t#{{pane_pid}}\t#{{@vendetta_agents}}\t#{{@vendetta_launch}}"),
        ])
        .ok()?;
    let mut fields = location.trim_end_matches('\n').split('\t');
    if fields.next() != Some(session) || fields.next() != Some(pane) {
        return None;
    }
    let (Some(project), Some(tab)) = (fields.next(), fields.next()) else {
        return None;
    };
    let managed = if let (Some(root), Some(owner), Some(metadata)) =
        (fields.next(), fields.next(), fields.next())
        && root.parse::<u32>().ok() == Some(pid)
        && !start.is_empty()
        && process_start(pid) == start
    {
        Some(managed::project(owner, metadata, pid).is_some())
    } else {
        None
    };
    Some(HookPane {
        project: project.into(),
        tab: tab.into(),
        managed,
    })
}

fn parse_pane_fields<A>(p: &[&str]) -> Result<Pane<A>> {
    if p.len() != 16 && p.len() != 18 {
        bail!("Invalid tmux pane record");
    }
    // tmux 3.8 leaves a dead pane's pid empty.
    let pid = match p[11] {
        "" if p[13] == "1" => 0,
        pid => pid.parse()?,
    };
    Ok(Pane {
        server: String::new(),
        session: p[0].into(),
        session_name: p[1].into(),
        managed_project: if p.len() == 18 {
            managed::project(p[15], p[16], pid).map(|_| p[1].to_owned())
        } else {
            None
        },
        attached: p[2] != "0",
        activity: p[3].parse()?,
        window: p[4].into(),
        window_index: p[5].parse()?,
        window_name: p[6].into(),
        window_active: p[7] == "1",
        id: p[8].into(),
        index: p[9].parse()?,
        active: p[10] == "1",
        pid,
        command: p[12].into(),
        dead: p[13] == "1",
        title: p[14].into(),
        title_fixed: false,
        cwd: p[p.len() - 1].into(),
        program: None,
        agents: vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_exit_with_words_is_a_refusal() {
        let failed_as = |args: &[&str], script: &str| {
            let mut command = vendetta_instance::command("sh");
            command.args(["-c", script]);
            failure(args, &bounded(command, Duration::from_secs(5)).unwrap())
        };
        let failed = |script: &str| failed_as(&["bind-key"], script);
        let refused = failed("echo 'unknown key: x' >&2; exit 1");
        assert!(refused.is::<Refused>());
        assert_eq!(refused.to_string(), "unknown key: x");
        for script in [
            "kill -9 $$",
            "echo 'unknown key: x' >&2; kill -9 $$",
            "exit 1",
            "echo >&2; exit 1",
            "echo text of a pane; exit 1",
        ] {
            let error = failed(script);
            assert!(!error.is::<Refused>(), "{script}: {error}");
            assert!(error.to_string().starts_with("tmux ended with"), "{error}");
            assert!(!error.to_string().contains("pane"), "{error}");
        }
        let unparsed = failed_as(
            &["source-file", "k"],
            "echo k:1: unknown command: x; exit 1",
        );
        assert!(unparsed.is::<Refused>());
        assert_eq!(unparsed.to_string(), "k:1: unknown command: x");
        let silent = failed_as(&["source-file", "k"], "exit 1");
        assert!(!silent.is::<Refused>());
    }

    #[test]
    fn a_command_that_does_not_answer_is_killed() {
        let mut echo = vendetta_instance::command("sh");
        echo.args(["-c", "printf out; printf err >&2"]);
        let output = bounded(echo, Duration::from_secs(5)).unwrap();
        assert_eq!(
            (&output.stdout[..], &output.stderr[..]),
            (&b"out"[..], &b"err"[..])
        );
        let started = Instant::now();
        let mut sleep = vendetta_instance::command("sleep");
        sleep.arg("30");
        let error = bounded(sleep, Duration::from_millis(200)).unwrap_err();
        assert!(error.to_string().contains("did not answer"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn client_viewers_track_native_window_zoom_and_input_without_session_wide_exclusion() {
        let viewers = |clients| viewers_in_clients(clients, "@1", "%1").unwrap();
        assert_eq!(viewers(""), "");
        assert_eq!(viewers("/dev/pts/1\t7\t@2\t0\t%2"), "");
        assert_eq!(viewers("/dev/pts/1\t7\t@1\t0\t%2"), "/dev/pts/1 7");
        assert_eq!(viewers("/dev/pts/1\t7\t@1\t1\t%2"), "");
        assert_eq!(viewers("/dev/pts/1\t7\t@1\t1\t%1"), "/dev/pts/1 7");
        assert_eq!(
            viewers("/dev/pts/2\t9\t@1\t1\t%1\n/dev/pts/1\t7\t@1\t0\t%3"),
            "/dev/pts/1 7 /dev/pts/2 9"
        );
        assert!(viewers_in_clients("/dev/pts/1\t7\t@1\t1\t%1\ninvalid", "@1", "%1").is_err());
        assert!(viewers_in_clients("/dev/pts/1\tx\t@1\t1\t%1", "@1", "%1").is_err());
    }

    #[test]
    fn native_pane_ownership_keeps_real_session_and_rejects_unmatched_metadata() {
        let pid = std::process::id().to_string();
        let owner = "v1-01234567-89ab-cdef-0123-456789abcdef";
        let metadata = serde_json::json!({
            "owner": owner,
            "project": "name-before-rename",
            "pid": std::process::id(),
            "start": process_start(std::process::id()),
        })
        .to_string();
        let mut fields = [
            "$1",
            "real-project",
            "1",
            "0",
            "@2",
            "0",
            "Agents",
            "1",
            "%3",
            "0",
            "1",
            &pid,
            "omp",
            "0",
            "Agent",
            owner,
            &metadata,
            "/tmp",
        ];
        let pane = parse_pane_fields::<()>(&fields).unwrap();
        assert_eq!(pane.managed_project.as_deref(), Some("real-project"));
        assert_eq!(pane.project(), "real-project");
        assert_eq!(pane.location().target, "$1:@2.%3");
        fields[15] = "";
        let ordinary = parse_pane_fields::<()>(&fields).unwrap();
        assert!(ordinary.managed_project.is_none());
        assert_eq!(ordinary.project(), "real-project");
        fields[15] = owner;
        fields[16] = "{}";
        assert!(
            parse_pane_fields::<()>(&fields)
                .unwrap()
                .managed_project
                .is_none()
        );
    }

    #[test]
    fn names_and_paths_are_not_shell_parsed() {
        let line = [
            "$1",
            "[work with spaces]",
            "1",
            "42",
            "@2",
            "3",
            "a: 'tab'",
            "1",
            "%4",
            "0",
            "1",
            "123",
            "node",
            "0",
            "Agent title",
            "/tmp/a b/it's",
        ]
        .join("\t");
        let fields: Vec<_> = line.split('\t').collect();
        let p = parse_pane_fields::<()>(&fields).unwrap();
        assert_eq!(p.window_name, "a: 'tab'");
        assert_eq!(p.cwd, "/tmp/a b/it's");
    }

    #[test]
    fn a_dead_pane_may_have_no_pid() {
        let pane = |pid: &str, dead: &str| {
            parse_pane_fields::<()>(&[
                "$1", "work", "1", "42", "@2", "3", "tab", "1", "%4", "0", "1", pid, "true", dead,
                "title", "/tmp",
            ])
        };
        let dead = pane("", "1").unwrap();
        assert!(dead.dead);
        assert_eq!(dead.pid, 0);
        assert!(pane("", "0").is_err());
    }

    #[test]
    fn a_tab_in_a_path_or_window_name_moves_no_field() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("a\tb");
        std::fs::create_dir(&cwd).unwrap();
        let cwd = std::fs::canonicalize(cwd).unwrap();
        let tmux = Tmux {
            socket: dir.path().join("owned.sock"),
        };
        let started = tmux
            .command()
            .args(["-f", "/dev/null", "new-session", "-d", "-s", "work", "-c"])
            .arg(&cwd)
            .arg("sleep 30")
            .status()
            .unwrap();
        assert!(started.success());
        // tmux 3.8 refuses a tab in a window's name; 3.5 keeps it.
        let _ = tmux
            .command()
            .args(["new-window", "-d", "-n", "x\ty", "-c"])
            .arg(&cwd)
            .arg("sleep 30")
            .status();
        let panes = tmux.raw_panes::<()>();
        let sessions = tmux.sessions();
        let _ = tmux.command().arg("kill-server").status();
        let panes = panes.unwrap();
        assert!(!panes.is_empty());
        for pane in &panes {
            assert_eq!(std::path::Path::new(&pane.cwd), cwd);
            assert!(!pane.window_name.contains('\t'), "{}", pane.window_name);
            assert_eq!(pane.session_name, "work");
            assert!(pane.pid > 0 && !pane.dead);
        }
        let (_, sessions) = sessions.unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].name, "work");
        assert_eq!(std::path::Path::new(&sessions[0].cwd), cwd);
    }

    #[test]
    fn a_server_keeps_its_identity_and_a_new_one_at_the_socket_gets_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let tmux = Tmux {
            socket: dir.path().join("owned.sock"),
        };
        let start = || {
            let started = tmux
                .command()
                .args([
                    "-f",
                    "/dev/null",
                    "new-session",
                    "-d",
                    "-s",
                    "work",
                    "sleep 30",
                ])
                .status()
                .unwrap();
            assert!(started.success());
        };
        let pid = |key: &str| server_parts(key).unwrap().1;
        start();
        let first = tmux.server_key().unwrap();
        let printed = tmux
            .call(&["display-message", "-p", "#{pid}"])
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        assert_eq!(pid(&first), printed);
        assert_eq!(tmux.server_key().unwrap(), first);
        let _ = tmux.command().arg("kill-server").status();
        while tmux.server_running().unwrap() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let gone = tmux.server_key().unwrap();
        assert!(server_parts(&gone).is_none(), "{gone}");
        start();
        let second = tmux.server_key().unwrap();
        let _ = tmux.command().arg("kill-server").status();
        assert_ne!(second, first);
        assert!(pid(&second) > 0);
    }

    /// The idle check's input activity is one tmux process; it changes when
    /// the pane's input revision does.
    #[test]
    fn input_activity_reads_revision_and_viewers_together() {
        let dir = tempfile::tempdir().unwrap();
        let tmux = Tmux {
            socket: dir.path().join("owned.sock"),
        };
        let started = tmux
            .command()
            .args([
                "-f",
                "/dev/null",
                "new-session",
                "-d",
                "-s",
                "work",
                "sleep 30",
            ])
            .status()
            .unwrap();
        assert!(started.success());
        let key = tmux.server_key().unwrap();
        let ids = tmux
            .call(&["display-message", "-p", "#{pane_id} #{window_id}"])
            .unwrap();
        let (pane, window) = ids.trim().split_once(' ').unwrap();
        let shown = TerminalRef::new(key.clone(), format!("work:{window}.{pane}"));
        let read = || tmux.input_activity(&key, pane, &shown);
        let before = read();
        let revised = tmux
            .call(&[
                "set-option",
                "-p",
                "-t",
                pane,
                "@vendetta_input_revision",
                "7",
            ])
            .map(|_| read());
        // The same whether asked for alone or read by a listing just before.
        let alone = tmux.input_revisions();
        let listed = tmux
            .raw_panes::<()>()
            .map(|_| MARKS.lock().unwrap()[&tmux.socket].1.clone());
        let after = tmux.input_revisions();
        let elsewhere = tmux.input_activity(
            &key,
            pane,
            &TerminalRef::new("other".into(), shown.target.clone()),
        );
        let _ = tmux.command().arg("kill-server").status();
        assert_eq!(before.unwrap(), ";");
        assert_eq!(revised.unwrap().unwrap(), "7;");
        assert_eq!(alone, format!("{pane} 7\n"));
        assert_eq!(listed.unwrap(), alone);
        assert_eq!(after, alone);
        assert!(elsewhere.is_err());
    }

    #[test]
    fn a_screen_is_read_with_the_title_drawn_on_it() {
        let dir = tempfile::tempdir().unwrap();
        let tmux = Tmux {
            socket: dir.path().join("titled.sock"),
        };
        let args = ["-f", "/dev/null", "new-session", "-d", "-s", "work", "cat"];
        assert!(tmux.command().args(args).status().unwrap().success());
        let titled = |title: &str| {
            let args = ["select-pane", "-t", "work:0.0", "-T", title];
            assert!(tmux.command().args(args).status().unwrap().success());
            tmux.screen("work:0.0", None).map(|screen| screen.title)
        };
        let (asking, none) = (titled("[ ! ] a | b"), titled(""));
        let _ = tmux.command().arg("kill-server").status();
        assert_eq!(asking.unwrap().as_deref(), Some("[ ! ] a | b"));
        assert_eq!(none.unwrap().as_deref(), Some(""));
    }

    #[test]
    fn fit_sizes_only_an_owned_agents_window_set_by_no_one() {
        let dir = tempfile::tempdir().unwrap();
        let tmux = Tmux {
            socket: dir.path().join("owned.sock"),
        };
        let run = |args: &[&str]| {
            assert!(tmux.command().args(args).status().unwrap().success());
        };
        run(&[
            "-f",
            "/dev/null",
            "new-session",
            "-d",
            "-s",
            "work",
            "-x",
            "200",
            "-y",
            "60",
            "sleep 30",
        ]);
        run(&["split-window", "-t", "work:0", "sleep 30"]);
        run(&["split-window", "-t", "work:0", "sleep 30"]);
        run(&["new-window", "-t", "work:1", "sleep 30"]);
        run(&["split-window", "-t", "work:1", "sleep 30"]);
        let owner = "v1-0123abcd-0123-4567-89ab-0123456789ab";
        run(&[
            "set-option",
            "-w",
            "-t",
            "work:0",
            managed::WINDOW_OPTION,
            owner,
        ]);
        let size = |target: &str| {
            tmux.call(&["display-message", "-p", "-t", target,
                "#{pane_width}x#{pane_height} #{window_zoomed_flag} #{window_width}x#{window_height}"])
                .unwrap()
                .trim()
                .to_owned()
        };
        let panes = tmux.raw_panes::<()>().unwrap();
        let at = |window: &str, index: usize| {
            panes
                .iter()
                .filter(|pane| pane.window_index.to_string() == window)
                .nth(index)
                .unwrap()
                .location()
        };
        let agent = at("0", 1);
        let pane = vendetta_terminal::split_target(&agent.target)
            .unwrap()
            .2
            .unwrap()
            .to_owned();
        tmux.fit(None, &agent, 120, 30).unwrap();
        let fitted = size(&pane);
        let local = tmux
            .call(&["show-options", "-wq", "-t", &pane, "window-size"])
            .unwrap();
        // A window someone else owns keeps its size and layout.
        let other = at("1", 0);
        let other_pane = vendetta_terminal::split_target(&other.target)
            .unwrap()
            .2
            .unwrap()
            .to_owned();
        let before = size(&other_pane);
        tmux.fit(None, &other, 120, 30).unwrap();
        let ordinary = size(&other_pane);
        // A size set by hand stays the owner's.
        run(&["resize-window", "-t", "work:0", "-x", "150", "-y", "40"]);
        tmux.fit(None, &agent, 100, 20).unwrap();
        let manual = size(&pane);
        assert!(tmux.fit(None, &agent, 5, 2).is_err());
        let _ = tmux.command().arg("kill-server").status();
        assert_eq!(fitted, "120x30 1 120x30");
        assert!(local.trim().is_empty(), "{local}");
        assert_eq!(ordinary, before);
        assert_eq!(manual, "150x40 1 150x40");
    }
}
