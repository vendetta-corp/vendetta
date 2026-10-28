//! The tmux host Muxscope shows agents in: the pane tree, navigation, screen
//! capture, typed input pinned to a pane's exact process, and the native
//! panes Muxscope launches into each project's Agents window. It knows
//! nothing about agents; a pane carries whatever its caller places in it.
use anyhow::{Context, Result, bail, ensure};
use muxscope_protocol::process::process_start;
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    process::Command,
};

pub mod input;
mod managed;

pub use managed::{WINDOW_OPTION, canonical_socket, queue};
pub use muxscope_protocol::process::server_identity;

/// One pane of the tmux tree, with whatever its caller places in it.
#[derive(Clone, Debug, Serialize)]
pub struct Pane<A = ()> {
    pub server: String,
    pub session: String,
    pub session_name: String,
    pub managed_project: Option<String>,
    pub attached: bool,
    pub activity: u64,
    pub window: String,
    pub window_index: u32,
    pub window_name: String,
    pub window_active: bool,
    pub id: String,
    pub index: u32,
    pub active: bool,
    pub pid: u32,
    pub command: String,
    pub title: String,
    pub cwd: String,
    pub dead: bool,
    pub agents: Vec<A>,
}

pub fn is_shell(command: &str) -> bool {
    matches!(
        command
            .rsplit('/')
            .next()
            .unwrap_or(command)
            .trim_start_matches('-'),
        "sh" | "bash" | "dash" | "zsh" | "fish" | "ksh" | "mksh" | "tcsh" | "csh" | "nu"
    )
}

impl<A> Pane<A> {
    pub fn location(&self) -> TerminalRef {
        TerminalRef::new(
            self.server.clone(),
            format!("{}:{}.{}", self.session, self.window, self.id),
        )
    }

    pub fn tmux(&self) -> Result<Tmux> {
        self.location().tmux()
    }

    /// The real tmux project session is authoritative, including after renames.
    pub fn project(&self) -> &str {
        &self.session_name
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct TerminalRef {
    pub server: String,
    pub target: String,
}

impl TerminalRef {
    pub fn new(server: String, target: String) -> Self {
        Self { server, target }
    }

    pub fn tmux(&self) -> Result<Tmux> {
        let (socket, _, start, boot) =
            server_parts(&self.server).context("Missing exact physical server identity")?;
        ensure!(
            !start.is_empty() && boot.is_some(),
            "Incomplete physical server lifetime"
        );
        let tmux = Tmux {
            socket: PathBuf::from(socket),
        };
        ensure!(
            tmux.server_running()? && tmux.server_key()? == self.server,
            "Physical terminal server changed"
        );
        Ok(tmux)
    }
}

#[derive(Clone)]
pub struct Tmux {
    pub socket: PathBuf,
}

pub fn validate_session(name: &str, cwd: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty() && !name.chars().any(char::is_control) && !name.contains(':'),
        "Enter a session name without colons or control characters"
    );
    ensure!(
        Path::new(cwd).is_absolute() && !cwd.chars().any(char::is_control),
        "Give the folder's full path, starting with /"
    );
    ensure!(Path::new(cwd).is_dir(), "{cwd} is not an existing folder");
    Ok(())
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

pub enum LaunchDestination<'a> {
    Existing {
        server: &'a str,
        session_id: &'a str,
    },
    New {
        name: &'a str,
    },
}

#[derive(Debug)]
pub struct LaunchReceipt {
    pub target: String,
    pub server_key: String,
    pub launch_token: Option<String>,
}

impl LaunchReceipt {
    pub fn location(&self) -> TerminalRef {
        TerminalRef::new(self.server_key.clone(), self.target.clone())
    }
}

/// A project session.
#[derive(Clone, Debug, Serialize)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub cwd: String,
    pub attached_clients: u32,
    pub activity: u64,
}

/// The process a pane was started with, identified by pid and start time.
pub struct Root {
    pub target: String,
    pub server: String,
    pub pane_pid: u32,
    pub pane_start: String,
}

/// A pane's visible screen and cursor.
pub struct Screen {
    pub text: String,
    pub width: u16,
    pub height: u16,
    pub cursor_x: u16,
    pub cursor_y: u16,
    pub cursor_visible: bool,
}

/// Where a hook's process runs: its project, tab, and, when its pane's root
/// is exactly that process, whether Muxscope launched it.
pub struct HookPane {
    pub project: String,
    pub tab: String,
    pub managed: Option<bool>,
}

impl Tmux {
    pub fn new(socket: Option<PathBuf>) -> Result<Self> {
        // Inside tmux, the client's own server; elsewhere tmux's default,
        // which need not be running.
        let socket = socket
            .or_else(|| {
                let tmux = std::env::var("TMUX").ok()?;
                let socket = tmux.rsplitn(3, ',').nth(2)?;
                (!socket.is_empty()).then(|| PathBuf::from(socket))
            })
            .unwrap_or_else(muxscope_protocol::default_tmux_socket);
        let socket = canonical_socket(&socket)?;
        Ok(Self { socket })
    }

    pub fn server_key(&self) -> Result<String> {
        if self.server_running()? {
            let raw = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
            let key = server_identity(raw.trim());
            ensure!(server_parts(&key).is_some(), "Missing server lifetime");
            Ok(key)
        } else {
            Ok(canonical_socket(&self.socket)?
                .to_str()
                .context("Non-UTF8 socket")?
                .to_owned())
        }
    }

    /// tmux leaves its socket inode behind after a clean server shutdown.
    /// Only a missing/refused connection establishes absence; other errors fail closed.
    pub fn server_running(&self) -> Result<bool> {
        match std::os::unix::net::UnixStream::connect(&self.socket) {
            Ok(_) => Ok(true),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error).context("Cannot establish tmux server availability"),
        }
    }

    pub fn command(&self) -> Command {
        let mut cmd = Command::new("tmux");
        cmd.args(["-u", "-S"]).arg(&self.socket);
        cmd
    }

    pub fn call(&self, args: &[&str]) -> Result<String> {
        let output = self.command().args(args).output()?;
        if !output.status.success() {
            bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// A client sees all panes of an unzoomed window, or only its zoomed pane.
    /// Window IDs also cover a window linked into a different project session.
    pub fn pane_viewers<A>(&self, pane: &Pane<A>) -> Result<String> {
        ensure!(self.server_key()? == pane.server, "Terminal server changed");
        let clients = self.call(&[
            "list-clients",
            "-F",
            "#{client_name}\x1f#{client_activity}\x1f#{window_id}\x1f#{window_zoomed_flag}\x1f#{pane_id}",
        ])?;
        ensure!(self.server_key()? == pane.server, "Terminal server changed");
        viewers_in_clients(&clients, &pane.window, &pane.id)
    }

    pub fn panes<A>(&self) -> Result<Vec<Pane<A>>> {
        if self.server_running()? {
            self.raw_panes()
        } else {
            Ok(Vec::new())
        }
    }

    pub fn raw_panes<A>(&self) -> Result<Vec<Pane<A>>> {
        let server = self.server_key()?;
        // A literal separator, not a shell-escaped or tmux-escaped tab.
        let format = [
            "session_id",
            "session_name",
            "session_attached",
            "session_activity",
            "window_id",
            "window_index",
            "window_name",
            "window_active",
            "pane_id",
            "pane_index",
            "pane_active",
            "pane_pid",
            "pane_current_command",
            "pane_current_path",
            "pane_dead",
            "pane_title",
            "@muxscope_agents",
            "@muxscope_launch",
        ]
        .map(|s| format!("#{{{s}}}"))
        .join("\x1f");
        // A user server may intentionally survive its last session.
        // Guard enumeration in the same queue without suppressing other errors.
        let raw = self.call(&[
            "if-shell",
            "-F",
            "#{session_id}",
            &queue(&["list-panes", "-a", "-F", &format]),
        ])?;
        let mut panes = Vec::new();
        for line in raw.lines() {
            let fields: Vec<_> = line.split('\x1f').collect();
            ensure!(fields.len() == 18, "Invalid physical pane record");
            let mut pane = parse_pane_fields(&fields)?;
            pane.server = server.clone();
            panes.push(pane);
        }
        ensure!(
            self.server_key()? == server,
            "Physical server changed during discovery"
        );
        Ok(panes)
    }

    pub fn screen(&self, pane: &str) -> Result<Screen> {
        // One tmux command queue keeps metadata and screen capture together and
        // avoids a second process launch on every preview frame.
        let capture = self.call(&["display-message", "-p", "-t", pane,
            "#{pane_width}\x1f#{pane_height}\x1f#{cursor_x}\x1f#{cursor_y}\x1f#{cursor_flag}\x1f#{pane_tty}",
            ";", "capture-pane", "-e", "-N", "-p", "-t", pane])?;
        let (metadata, text) = capture
            .split_once('\n')
            .context("Missing tmux preview metadata")?;
        let fields: Vec<_> = metadata.split('\x1f').collect();
        anyhow::ensure!(fields.len() == 6, "Invalid tmux preview metadata");
        if muxscope_protocol::process::descriptor(std::process::id(), 0)
            .is_some_and(|path| path.to_string_lossy() == fields[5])
        {
            bail!(
                "This pane is running Muxscope.\nSelect another session, tab, or pane to preview it."
            );
        }
        Ok(Screen {
            text: text.to_owned(),
            width: fields[0].parse()?,
            height: fields[1].parse()?,
            cursor_x: fields[2].parse()?,
            cursor_y: fields[3].parse()?,
            cursor_visible: fields[4] == "1",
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

    pub fn navigation_client<'a>(&self, client: Option<&'a str>) -> Result<Option<Cow<'a, str>>> {
        if let Some(client) = client {
            return Ok(Some(Cow::Borrowed(client)));
        }
        let environment = match std::env::var("TMUX") {
            Ok(environment) => environment,
            Err(std::env::VarError::NotPresent) => return Ok(None),
            Err(error) => return Err(error).context("Invalid originating tmux context"),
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
        let pane = std::env::var("TMUX_PANE").context("Missing originating pane; pass --client")?;
        ensure!(!pane.is_empty(), "Missing originating pane; pass --client");
        let clients = self.call(&["list-clients", "-F", "#{client_name}\x1f#{pane_id}"])?;
        let mut matches = clients.lines().filter_map(|line| {
            let (name, current) = line.split_once('\x1f')?;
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

    pub fn open(&self, client: Option<&str>, location: &TerminalRef) -> Result<()> {
        let client = self.navigation_client(client)?;
        let client = client.as_deref();
        let physical = location.tmux()?;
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
            self.jump(client, &location.target)
        } else {
            let status = self
                .command()
                .env_remove("TMUX")
                .args(["attach-session", "-t", &location.target])
                .status()?;
            ensure!(status.success(), "Terminal attachment failed");
            Ok(())
        }
    }

    pub fn create_session(&self, name: &str, cwd: &str) -> Result<TerminalRef> {
        validate_session(name, cwd)?;
        // Creation rejects duplicate names atomically; never attach to or reuse
        // an existing project as a fallback. Capture identity in the same queue.
        let receipt = self.call(&[
            "new-session",
            "-d",
            "-P",
            "-F",
            "#{socket_path},#{pid}\x1f#{session_id}",
            "-s",
            &literal_format_arg(name),
            "-c",
            &literal_format_arg(cwd),
        ])?;
        let (server, target) = receipt
            .trim_end()
            .split_once('\x1f')
            .context("Missing new session receipt; inspect tmux before retrying")?;
        ensure!(
            exact_id(target, '$'),
            "Invalid new session receipt; inspect tmux before retrying"
        );
        let location = TerminalRef::new(server_identity(server), target.to_owned());
        location.tmux()?;
        Ok(location)
    }

    /// The session named `project`, or a new ordinary one in the directory
    /// `cwd` gives. `server` is where the project was recorded, empty when
    /// unknown; a project of another socket is refused.
    pub fn open_project(
        &self,
        project: &str,
        server: &str,
        cwd: impl FnOnce() -> Result<String>,
    ) -> Result<String> {
        ensure!(
            !project.is_empty() && !project.chars().any(char::is_control) && !project.contains(':'),
            "The original project name is not a valid tmux session name"
        );
        let socket_and_pid = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
        let current = server_identity(socket_and_pid.trim());
        ensure!(
            !current.is_empty()
                && (server.is_empty() || server_namespace(&current) == server_namespace(server)),
            "This history belongs to a different tmux socket"
        );
        let sessions = self.call(&["list-sessions", "-F", "#{session_id}\x1f#{session_name}"])?;
        if let Some((id, _)) = sessions
            .lines()
            .filter_map(|line| line.split_once('\x1f'))
            .find(|(id, name)| exact_id(id, '$') && *name == project)
        {
            return Ok(id.to_owned());
        }
        let cwd = cwd()?;
        ensure!(
            !cwd.is_empty()
                && Path::new(&cwd).is_absolute()
                && !cwd.chars().any(char::is_control)
                && Path::new(&cwd).is_dir(),
            "The saved working directory is missing or unavailable: {cwd}"
        );
        // A project header opens an ordinary session, not one of its archived
        // conversations. Leave provider/session IDs out of the launch path.
        let target = self.call(&[
            "new-session",
            "-d",
            "-P",
            "-F",
            "#{session_id}",
            "-s",
            project,
            "-c",
            &cwd.replace('#', "##"),
        ])?;
        let target = target.trim();
        ensure!(
            exact_id(target, '$'),
            "tmux returned an invalid session target"
        );
        Ok(target.to_owned())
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
        let physical = location.tmux()?;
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
        self.call(&args)?;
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
            "#{session_id}\x1f#{session_name}\x1f#{session_path}\x1f#{session_attached}\x1f#{session_activity}",
        ])?;
        let current = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
        let mut sessions = Vec::new();
        for row in rows.lines() {
            let fields: Vec<_> = row.split('\x1f').collect();
            ensure!(
                fields.len() == 5
                    && fields[0].strip_prefix('$').is_some_and(|id| {
                        !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())
                    }),
                "Invalid tmux session discovery record"
            );
            sessions.push(Session {
                id: fields[0].to_owned(),
                name: fields[1].to_owned(),
                cwd: fields[2].to_owned(),
                attached_clients: fields[3].parse()?,
                activity: fields[4].parse()?,
            });
        }
        Ok((server_identity(current.trim()), sessions))
    }

    /// The last `lines` lines of a pane's screen and scrollback.
    pub fn capture<A>(&self, pane: &Pane<A>, lines: u32) -> Result<String> {
        pane.tmux()?.call(&[
            "capture-pane",
            "-p",
            "-J",
            "-t",
            &pane.id,
            "-S",
            &format!("-{lines}"),
        ])
    }

    /// An opaque revision that changes whenever someone types into the pane.
    pub fn input_revision(&self, server: &str, pane: &str) -> Result<String> {
        let revision = TerminalRef::new(server.to_owned(), pane.to_owned())
            .tmux()?
            .call(&[
                "display-message",
                "-p",
                "-t",
                pane,
                "#{@muxscope_input_revision}",
            ])?;
        Ok(revision.trim().to_owned())
    }

    /// Every pane's input revision.
    pub fn input_revisions(&self) -> String {
        self.call(&[
            "list-panes",
            "-a",
            "-F",
            "#{pane_id} #{@muxscope_input_revision}",
        ])
        .unwrap_or_default()
    }
}

/// Each client showing the pane with its last input time, sorted. An attached
/// terminal counts as activity only when someone uses it.
fn viewers_in_clients(clients: &str, window: &str, pane: &str) -> Result<String> {
    let mut viewers = Vec::new();
    for client in clients.lines() {
        let mut fields = client.split('\x1f');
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
    Ok(viewers.join("\n"))
}

/// A tmux ID such as `$1`, `@2`, or `%3`.
pub fn exact_id(value: &str, prefix: char) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
}

/// The tmux pane a hook process runs in: server, session, and pane.
pub fn hook_placement() -> Option<(String, String, String)> {
    let tmux = std::env::var("TMUX").ok()?;
    let pane = std::env::var("TMUX_PANE").ok()?;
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
            "#{session_id}\x1f#{pane_id}\x1f#{session_name}\x1f#{window_index}: #{window_name}\x1f#{pane_pid}\x1f#{@muxscope_agents}\x1f#{@muxscope_launch}",
        ])
        .ok()?;
    let mut fields = location.trim_end_matches('\n').split('\x1f');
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

/// A pane from one `list-panes` record.
pub fn parse_pane<A>(line: &str) -> Result<Pane<A>> {
    let p: Vec<_> = line.split('\x1f').collect();
    parse_pane_fields(&p)
}

fn parse_pane_fields<A>(p: &[&str]) -> Result<Pane<A>> {
    if p.len() != 16 && p.len() != 18 {
        bail!("Invalid tmux pane record");
    }
    // tmux 3.8 leaves a dead pane's pid empty.
    let pid = match p[11] {
        "" if p[14] == "1" => 0,
        pid => pid.parse()?,
    };
    Ok(Pane {
        server: String::new(),
        session: p[0].into(),
        session_name: p[1].into(),
        managed_project: if p.len() == 18 {
            managed::project(p[16], p[17], pid).map(|_| p[1].to_owned())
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
        cwd: p[13].into(),
        dead: p[14] == "1",
        title: p[15].into(),
        agents: vec![],
    })
}

/// `(socket, pid, start, boot)` of a server identity.
pub fn server_parts(server: &str) -> Option<(&str, u32, &str, Option<&str>)> {
    let (prefix, last) = server.rsplit_once(',')?;
    let (prefix, start, boot) = if last.parse::<u64>().is_ok() {
        (prefix, last, None)
    } else {
        let (prefix, start) = prefix.rsplit_once(',')?;
        (prefix, start, Some(last))
    };
    start.parse::<u64>().ok()?;
    let (socket, pid) = prefix.rsplit_once(',')?;
    (!socket.is_empty()).then_some((socket, pid.parse().ok()?, start, boot))
}

/// The socket a server identity names, across the server's lifetimes.
pub fn server_namespace(server: &str) -> &str {
    server_parts(server).map_or(server, |(socket, ..)| socket)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_viewers_track_native_window_zoom_and_input_without_session_wide_exclusion() {
        let viewers = |clients| viewers_in_clients(clients, "@1", "%1").unwrap();
        assert_eq!(viewers(""), "");
        assert_eq!(viewers("/dev/pts/1\x1f7\x1f@2\x1f0\x1f%2"), "");
        assert_eq!(viewers("/dev/pts/1\x1f7\x1f@1\x1f0\x1f%2"), "/dev/pts/1 7");
        assert_eq!(viewers("/dev/pts/1\x1f7\x1f@1\x1f1\x1f%2"), "");
        assert_eq!(viewers("/dev/pts/1\x1f7\x1f@1\x1f1\x1f%1"), "/dev/pts/1 7");
        assert_eq!(
            viewers("/dev/pts/2\x1f9\x1f@1\x1f1\x1f%1\n/dev/pts/1\x1f7\x1f@1\x1f0\x1f%3"),
            "/dev/pts/1 7\n/dev/pts/2 9"
        );
        assert!(
            viewers_in_clients("/dev/pts/1\x1f7\x1f@1\x1f1\x1f%1\ninvalid", "@1", "%1").is_err()
        );
        assert!(viewers_in_clients("/dev/pts/1\x1fx\x1f@1\x1f1\x1f%1", "@1", "%1").is_err());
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
            "/tmp",
            "0",
            "Agent",
            owner,
            &metadata,
        ];
        let pane = parse_pane_fields::<()>(&fields).unwrap();
        assert_eq!(pane.managed_project.as_deref(), Some("real-project"));
        assert_eq!(pane.project(), "real-project");
        assert_eq!(pane.location().target, "$1:@2.%3");
        fields[16] = "";
        let ordinary = parse_pane_fields::<()>(&fields).unwrap();
        assert!(ordinary.managed_project.is_none());
        assert_eq!(ordinary.project(), "real-project");
        fields[16] = owner;
        fields[17] = "{}";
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
            "/tmp/a b/it's",
            "0",
            "Agent title",
        ]
        .join("\x1f");
        let p = parse_pane::<()>(&line).unwrap();
        assert_eq!(p.window_name, "a: 'tab'");
        assert_eq!(p.cwd, "/tmp/a b/it's");
    }

    #[test]
    fn a_dead_pane_may_have_no_pid() {
        let pane = |pid: &str, dead: &str| {
            parse_pane::<()>(
                &[
                    "$1", "work", "1", "42", "@2", "3", "tab", "1", "%4", "0", "1", pid, "true",
                    "/tmp", dead, "title",
                ]
                .join("\x1f"),
            )
        };
        let dead = pane("", "1").unwrap();
        assert!(dead.dead);
        assert_eq!(dead.pid, 0);
        assert!(pane("", "0").is_err());
    }
}
