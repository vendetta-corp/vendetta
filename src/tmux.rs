use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    fs::{self, File},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

use crate::codex::Agent;
use crate::providers::{resume_arguments, safe_session_id, session_metadata, session_roots};
use muxscope_protocol::Provider;

#[derive(Clone, Debug, Serialize)]
pub struct Pane {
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
    pub agents: Vec<Agent>,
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

impl Pane {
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
        let (socket, _, start, boot) = crate::history::server_parts(&self.server)
            .context("Missing exact physical server identity")?;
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
        Path::new(cwd).is_absolute()
            && !cwd.chars().any(char::is_control)
            && Path::new(cwd).is_dir(),
        "Cwd must be an existing absolute directory"
    );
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

pub(crate) enum LaunchDestination<'a> {
    Existing {
        server: &'a str,
        session_id: &'a str,
    },
    New {
        name: &'a str,
    },
}

#[derive(Debug)]
pub(crate) struct LaunchReceipt {
    pub target: String,
    pub server_key: String,
    pub launch_token: Option<String>,
}

impl LaunchReceipt {
    pub fn location(&self) -> TerminalRef {
        TerminalRef::new(self.server_key.clone(), self.target.clone())
    }
}

#[derive(Deserialize, Serialize)]
struct SavedLaunch {
    provider: String,
    cwd: String,
    command: Vec<String>,
    #[serde(default)]
    session: Option<String>,
}

impl SavedLaunch {
    fn validate(&self, entry: &crate::history::Entry) -> Result<()> {
        ensure!(
            self.provider == entry.provider
                && self.cwd == entry.cwd
                && self
                    .session
                    .as_deref()
                    .is_none_or(|id| id == entry.session_id),
            "original launch provider/cwd/conversation changed"
        );
        validate_launch(
            &self.cwd,
            &self.command.iter().map(String::as_str).collect::<Vec<_>>(),
        )?;
        let executable = if self.command.first().is_some_and(|value| value == "env") {
            ensure!(
                self.command.get(1).is_some_and(|value| value == "--"),
                "Invalid saved env argv"
            );
            self.command
                .iter()
                .skip(2)
                .find(|value| !value.contains('='))
        } else {
            self.command.first()
        }
        .context("Missing original executable")?;
        ensure!(
            Path::new(executable).is_absolute()
                && fs::metadata(executable)
                    .is_ok_and(|meta| meta.is_file() && meta.mode() & 0o111 != 0),
            "Original executable is unavailable"
        );
        Ok(())
    }

    fn validate_profile(
        &self,
        profile: Option<(String, crate::session_profiles::Profile)>,
    ) -> Result<()> {
        let marker = format!("{}=", crate::session_profiles::MARKER);
        let recorded = self
            .command
            .iter()
            .find_map(|arg| arg.strip_prefix(&marker));
        match profile {
            Some((token, profile)) => {
                ensure!(
                    recorded == Some(token.as_str())
                        && self
                            .command
                            .ends_with(&crate::session_profiles::arguments(&profile)?),
                    "Original session capability profile changed"
                );
            }
            None => ensure!(
                recorded.is_none(),
                "Original session capability profile is unavailable"
            ),
        }
        Ok(())
    }
}

fn resume_store() -> Result<PathBuf> {
    let dir = crate::hooks::directory().join("conversation-launches");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let meta = fs::symlink_metadata(&dir)?;
    ensure!(
        meta.is_dir()
            && meta.uid() == fs::metadata("/proc/self")?.uid()
            && meta.mode() & 0o077 == 0,
        "Launch journal must be private and owned"
    );
    Ok(dir)
}

fn launch_key(parts: &[&str]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.len().to_le_bytes());
        hash.update(part.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

fn save_launch_value(path: &Path, value: &impl Serialize) -> Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(0x20000 | 0x800)
        .open(&temporary)?;
    serde_json::to_writer(&mut file, value)?;
    file.sync_all()?;
    fs::rename(temporary, path)?;
    File::open(path.parent().context("Missing launch directory")?)?.sync_all()?;
    Ok(())
}

fn read_private_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(0x20000 | 0x800)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == fs::metadata("/proc/self")?.uid()
            && meta.mode() & 0o077 == 0
            && meta.len() <= 1024 * 1024,
        "Invalid private launch snapshot"
    );
    Ok(Some(serde_json::from_reader(file)?))
}

fn process_launch_path(server: &str, pid: u32, start: &str) -> Result<PathBuf> {
    Ok(resume_store()?.join(format!(
        "process-{}.json",
        launch_key(&[server, &pid.to_string(), start])
    )))
}

fn conversation_launch_path(provider: &str, session: &str) -> Result<PathBuf> {
    Ok(resume_store()?.join(format!(
        "conversation-{}.json",
        launch_key(&[provider, session])
    )))
}

/// Shared by TUI restore and scheduler resume. Unknown launch outcomes remain
/// fenced across restarts; only an exact recorded pane root exit permits retry.
struct ResumeGuard {
    _lock: File,
    path: PathBuf,
}

#[derive(Deserialize, Serialize)]
struct ResumeIntent {
    receipt: Option<crate::master_start::Receipt>,
}

impl ResumeGuard {
    fn acquire(tmux: &Tmux, provider: &str, session: &str) -> Result<Self> {
        ensure!(safe_session_id(session), "Missing safe resume conversation");
        // A conversation runs once, wherever it is shown.
        let guard = Self::at(&resume_store()?, &launch_key(&[provider, session]))?;
        let mut panes = tmux.panes()?;
        let unplaced = crate::codex::Monitor::default().refresh(&mut panes);
        ensure!(
            !panes
                .iter()
                .flat_map(|pane| &pane.agents)
                .chain(unplaced.iter().map(|found| &found.agent))
                .any(|agent| agent.provider == provider && agent.session_id == session),
            "Conversation is already running"
        );
        Ok(guard)
    }

    fn at(dir: &Path, key: &str) -> Result<Self> {
        let lock = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(0x20000 | 0x800)
            .open(dir.join(format!("{key}.lock")))?;
        let meta = lock.metadata()?;
        ensure!(
            meta.is_file()
                && meta.uid() == fs::metadata("/proc/self")?.uid()
                && meta.mode() & 0o077 == 0,
            "Invalid private resume lock"
        );
        lock.try_lock()
            .context("Conversation resume is already in progress")?;
        let guard = Self {
            _lock: lock,
            path: dir.join(format!("{key}.json")),
        };
        if let Some(intent) = read_private_json::<ResumeIntent>(&guard.path)? {
            ensure!(
                intent
                    .receipt
                    .as_ref()
                    .is_some_and(crate::master_start::Receipt::exited),
                "Conversation launch is live or uncertain; refusing duplicate resume"
            );
        }
        Ok(guard)
    }

    fn claim(&self) -> Result<()> {
        save_launch_value(&self.path, &ResumeIntent { receipt: None })
    }

    fn record(&self, tmux: &Tmux, receipt: &LaunchReceipt) -> Result<()> {
        let receipt = tmux.master_receipt(&receipt.location())?;
        save_launch_value(
            &self.path,
            &ResumeIntent {
                receipt: Some(receipt),
            },
        )
    }
}

impl Tmux {
    fn remember_launch(
        &self,
        provider: &str,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
        base_len: usize,
        resume: Option<&ResumeGuard>,
    ) -> Result<LaunchReceipt> {
        let receipt = self.launch_command_with_resume(cwd, destination, command, resume)?;
        let root = self.master_receipt(&receipt.location())?;
        let saved = SavedLaunch {
            provider: provider.into(),
            cwd: cwd.into(),
            command: command[..base_len]
                .iter()
                .map(|value| (*value).into())
                .collect(),
            session: None,
        };
        save_launch_value(
            &process_launch_path(&root.server, root.pane_pid, &root.pane_start)?,
            &saved,
        )?;
        Ok(receipt)
    }

    pub(crate) fn validate_idle_restore(
        &self,
        entry: &crate::history::Entry,
        pane_pid: u32,
        pane_start: &str,
        persist: bool,
    ) -> Result<()> {
        ensure!(
            safe_session_id(&entry.session_id),
            "missing durable session identity"
        );
        if entry.provider == Provider::Claude {
            let (_, cwd) = session_metadata(
                Path::new(&entry.session_file),
                Provider::Claude,
                &entry.session_id,
            )
            .context("missing exact root Claude transcript")?;
            ensure!(
                cwd == entry.cwd,
                "Claude transcript working directory changed"
            );
        }
        let original = process_launch_path(&entry.server, pane_pid, pane_start)?;
        let mut saved = read_private_json::<SavedLaunch>(&original)?
            .context("missing durable launch arguments/environment")?;
        saved.validate(entry)?;
        saved.validate_profile(crate::session_profiles::restore(entry)?)?;
        if persist {
            saved.session = Some(entry.session_id.clone());
            // Bind only at shutdown, before the signal, not on status polling.
            save_launch_value(
                &process_launch_path(&entry.server, entry.pid, &entry.process_start)?,
                &saved,
            )?;
            save_launch_value(
                &conversation_launch_path(&entry.provider, &entry.session_id)?,
                &saved,
            )?;
        }
        Ok(())
    }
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
        let socket = crate::managed::canonical_socket(&socket)?;
        Ok(Self { socket })
    }

    pub fn server_key(&self) -> Result<String> {
        if self.server_running()? {
            let raw = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
            let key = crate::history::server_identity(raw.trim());
            ensure!(
                crate::history::server_parts(&key).is_some(),
                "Missing server lifetime"
            );
            Ok(key)
        } else {
            Ok(crate::managed::canonical_socket(&self.socket)?
                .to_str()
                .context("Non-UTF8 socket")?
                .to_owned())
        }
    }

    /// tmux leaves its socket inode behind after a clean server shutdown.
    /// Only a missing/refused connection establishes absence; other errors fail closed.
    pub(crate) fn server_running(&self) -> Result<bool> {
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
    pub(crate) fn pane_viewers(&self, pane: &Pane) -> Result<String> {
        ensure!(self.server_key()? == pane.server, "Terminal server changed");
        let clients = self.call(&[
            "list-clients",
            "-F",
            "#{client_name}\x1f#{client_activity}\x1f#{window_id}\x1f#{window_zoomed_flag}\x1f#{pane_id}",
        ])?;
        ensure!(self.server_key()? == pane.server, "Terminal server changed");
        viewers_in_clients(&clients, &pane.window, &pane.id)
    }

    pub fn panes(&self) -> Result<Vec<Pane>> {
        if self.server_running()? {
            self.raw_panes()
        } else {
            Ok(Vec::new())
        }
    }

    pub fn raw_panes(&self) -> Result<Vec<Pane>> {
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
            &crate::managed::queue(&["list-panes", "-a", "-F", &format]),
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

    pub fn preview(&self, pane: &str) -> Result<crate::preview::Preview> {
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
        if std::fs::read_link("/proc/self/fd/0")
            .is_ok_and(|path| path.to_string_lossy() == fields[5])
        {
            bail!(
                "This pane is running Muxscope.\nSelect another session, tab, or pane to preview it."
            );
        }
        Ok(crate::preview::Preview::new(
            text,
            fields[0].parse()?,
            fields[1].parse()?,
            fields[2].parse()?,
            fields[3].parse()?,
            fields[4] == "1",
        ))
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

    pub fn focus_master(&self, client: Option<&str>, project: &str) -> Result<()> {
        let mut panes = self.panes()?;
        crate::codex::Monitor::default().refresh(&mut panes);
        let target = master_target(&panes, project)?;
        self.open(client, &target)
    }

    /// Open the live agent in exactly `pane`; a pane without one is refused.
    pub fn focus_agent(&self, client: Option<&str>, pane: &str) -> Result<()> {
        ensure!(exact_id(pane, '%'), "Name a pane by its ID, such as %12");
        let mut panes = self.panes()?;
        crate::codex::Monitor::default().refresh(&mut panes);
        let target = panes
            .iter()
            .find(|candidate| {
                !candidate.dead && candidate.id == pane && !candidate.agents.is_empty()
            })
            .with_context(|| format!("No live agent runs in pane {pane}"))?;
        self.open(client, &target.location())
    }

    /// Open the most recently focused live agent other than the client's pane.
    pub fn focus_previous_agent(&self, client: Option<&str>) -> Result<()> {
        let client = self.navigation_client(client)?;
        let mut args = vec!["display-message", "-p"];
        if let Some(client) = client.as_deref() {
            args.extend(["-c", client]);
        }
        args.push("#{pane_id}");
        let current = self.call(&args)?;
        let recent = self.call(&["show-options", "-gqv", FOCUS_OPTION])?;
        let mut panes = self.panes()?;
        crate::codex::Monitor::default().refresh(&mut panes);
        match previous_agent(&panes, &recent, current.trim()) {
            Some(target) => self.open(client.as_deref(), &target),
            None => Ok(()),
        }
    }

    pub fn open(&self, client: Option<&str>, location: &TerminalRef) -> Result<()> {
        let client = self.navigation_client(client)?;
        let client = client.as_deref();
        let physical = location.tmux()?;
        let pane = physical
            .raw_panes()?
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
                &crate::managed::queue(&["resize-pane", "-Z", "-t", &location.target]),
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
        let location = TerminalRef::new(crate::history::server_identity(server), target.to_owned());
        location.tmux()?;
        Ok(location)
    }

    pub fn open_project(&self, entry: &crate::history::Entry) -> Result<String> {
        ensure!(
            !entry.project.is_empty()
                && !entry.project.chars().any(char::is_control)
                && !entry.project.contains(':'),
            "The original project name is not a valid tmux session name"
        );
        let socket_and_pid = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
        let server = crate::history::server_identity(socket_and_pid.trim());
        ensure!(
            !server.is_empty()
                && (entry.server.is_empty()
                    || crate::history::server_namespace(&server)
                        == crate::history::server_namespace(&entry.server)),
            "This history belongs to a different tmux socket"
        );
        let sessions = self.call(&["list-sessions", "-F", "#{session_id}\x1f#{session_name}"])?;
        if let Some((id, _)) = sessions
            .lines()
            .filter_map(|line| line.split_once('\x1f'))
            .find(|(id, name)| exact_id(id, '$') && *name == entry.project)
        {
            return Ok(id.to_owned());
        }
        let mut entry = entry.clone();
        recover_metadata(&mut entry)?;
        ensure!(
            !entry.cwd.is_empty()
                && Path::new(&entry.cwd).is_absolute()
                && !entry.cwd.chars().any(char::is_control)
                && Path::new(&entry.cwd).is_dir(),
            "The saved working directory is missing or unavailable: {}",
            entry.cwd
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
            &entry.project,
            "-c",
            &entry.cwd.replace('#', "##"),
        ])?;
        let target = target.trim();
        ensure!(
            exact_id(target, '$'),
            "tmux returned an invalid session target"
        );
        Ok(target.to_owned())
    }

    pub fn restore(&self, entry: &crate::history::Entry) -> Result<LaunchReceipt> {
        let mut entry = entry.clone();
        recover_metadata(&mut entry)?;
        let socket_and_pid = self
            .server_running()?
            .then(|| self.call(&["display-message", "-p", "#{socket_path},#{pid}"]))
            .transpose()?;
        let server = match &socket_and_pid {
            Some(identity) => crate::history::server_identity(identity.trim()),
            None => self
                .socket
                .to_str()
                .context("Non-UTF8 tmux socket")?
                .to_owned(),
        };
        ensure!(
            !server.is_empty()
                && (entry.server.is_empty()
                    || crate::history::server_namespace(&server)
                        == crate::history::server_namespace(&entry.server)),
            "This history belongs to a different tmux socket"
        );
        let guard = ResumeGuard::acquire(self, &entry.provider, &entry.session_id)?;
        if let Some(saved) = read_private_json::<SavedLaunch>(&process_launch_path(
            &entry.server,
            entry.pid,
            &entry.process_start,
        )?)? {
            saved.validate_profile(crate::session_profiles::restore(&entry)?)?;
            saved.validate(&entry)?;
            let resume = resume_arguments(&entry)?;
            let mut command: Vec<_> = saved.command.iter().map(String::as_str).collect();
            let base_len = command.len();
            command.extend(resume);
            validate_launch(&saved.cwd, &command)?;
            let receipt = self.remember_launch(
                &entry.provider,
                &saved.cwd,
                LaunchDestination::New {
                    name: &entry.project,
                },
                &command,
                base_len,
                Some(&guard),
            )?;
            guard.record(self, &receipt)?;
            return Ok(receipt);
        }
        let resume = resume_arguments(&entry)?;
        let provider = Provider::parse(&entry.provider)
            .with_context(|| format!("Cannot restore unknown provider: {}", entry.provider))?;
        let policy = crate::harnesses::policy(provider)?;
        let profile = crate::session_profiles::restore(&entry)?;
        let profile_arguments = profile
            .as_ref()
            .map(|(_, profile)| crate::session_profiles::arguments(profile))
            .transpose()?
            .unwrap_or_default();
        let profile_environment = profile
            .as_ref()
            .map(|(token, _)| format!("{}={token}", crate::session_profiles::MARKER));
        let executable = provider_executable(provider, Path::new(&entry.cwd))?;
        let mut command = Vec::new();
        policy.append_command(
            &mut command,
            executable.to_str().context("Non-UTF8 provider path")?,
            profile_environment.as_deref(),
        );
        command.extend(profile_arguments.iter().map(String::as_str));
        let base_len = command.len();
        command.extend(resume);
        let receipt = self.remember_launch(
            &entry.provider,
            &entry.cwd,
            LaunchDestination::New {
                name: &entry.project,
            },
            &command,
            base_len,
            Some(&guard),
        )?;
        guard.record(self, &receipt)?;
        Ok(receipt)
    }

    /// Start a native agent pane without changing the selected window or pane.
    /// The configured session names the real project session.
    pub(crate) fn schedule_launch(
        &self,
        provider: Provider,
        cwd: &str,
        session: &str,
        arguments: &[&str],
        session_id: Option<&str>,
    ) -> Result<LaunchReceipt> {
        let guard = session_id
            .map(|id| ResumeGuard::acquire(self, provider.as_str(), id))
            .transpose()?;
        let destination = LaunchDestination::New { name: session };
        if let Some(id) = session_id
            && let Some(saved) =
                read_private_json::<SavedLaunch>(&conversation_launch_path(provider.as_str(), id)?)?
        {
            ensure!(
                provider == saved.provider
                    && saved.session.as_deref() == Some(id)
                    && saved.cwd == cwd,
                "Scheduled resume differs from original launch"
            );
            saved.validate_profile(crate::session_profiles::lookup(
                provider.as_str(),
                id,
                None,
            )?)?;
            let mut command: Vec<_> = saved.command.iter().map(String::as_str).collect();
            let base_len = command.len();
            command.extend_from_slice(arguments);
            validate_launch(cwd, &command)?;
            let guard = guard.as_ref().context("Missing resume guard")?;
            let receipt = self.remember_launch(
                provider.as_str(),
                cwd,
                destination,
                &command,
                base_len,
                Some(guard),
            )?;
            guard.record(self, &receipt)?;
            return Ok(receipt);
        }
        let profile = session_id
            .map(|id| crate::session_profiles::lookup(provider.as_str(), id, None))
            .transpose()?
            .flatten();
        let executable = provider_executable(provider, Path::new(cwd))?;
        let policy = crate::harnesses::policy(provider)?;
        let environment = profile
            .as_ref()
            .map(|(token, _)| format!("{}={token}", crate::session_profiles::MARKER));
        let profile_arguments = profile
            .as_ref()
            .map(|(_, profile)| crate::session_profiles::arguments(profile))
            .transpose()?
            .unwrap_or_default();
        let mut command = Vec::with_capacity(
            4 + policy.environment.len()
                + policy.arguments.len()
                + profile_arguments.len()
                + arguments.len(),
        );
        policy.append_command(
            &mut command,
            executable.to_str().context("Non-UTF8 provider path")?,
            environment.as_deref(),
        );
        command.extend(profile_arguments.iter().map(String::as_str));
        let base_len = command.len();
        command.extend_from_slice(arguments);
        validate_launch(cwd, &command)?;
        let receipt = self.remember_launch(
            provider.as_str(),
            cwd,
            destination,
            &command,
            base_len,
            guard.as_ref(),
        )?;
        if let Some(guard) = &guard {
            guard.record(self, &receipt)?;
        }
        Ok(receipt)
    }

    /// Resolve an exact selected session to its real project name, or use a name
    /// directly. A stale exact selection never falls back to another project.
    pub(crate) fn launch_agent(
        &self,
        provider: Provider,
        cwd: &str,
        destination: LaunchDestination<'_>,
        arguments: &[&str],
    ) -> Result<LaunchReceipt> {
        let policy = crate::harnesses::policy(provider)?;
        let executable = provider_executable(provider, Path::new(cwd))?;
        let mut command = Vec::with_capacity(
            3 + policy.environment.len() + policy.arguments.len() + arguments.len(),
        );
        policy.append_command(
            &mut command,
            executable.to_str().context("Non-UTF8 provider path")?,
            None,
        );
        let base_len = command.len();
        command.extend_from_slice(arguments);
        self.remember_launch(
            provider.as_str(),
            cwd,
            destination,
            &command,
            base_len,
            None,
        )
    }

    pub(crate) fn launch_profile(
        &self,
        provider: Provider,
        cwd: &str,
        destination: LaunchDestination<'_>,
        profile: &crate::session_profiles::Profile,
        extra: &[&str],
    ) -> Result<LaunchReceipt> {
        ensure!(
            provider.as_str() == profile.provider.as_str(),
            "Session capability profile provider does not match launch provider"
        );
        let arguments = crate::session_profiles::arguments(profile)?;
        let policy = crate::harnesses::policy(provider)?;
        let executable = provider_executable(provider, Path::new(cwd))?;
        // Persist before any launch side effect. A lost receipt must never erase
        // the launch contract; the inherited marker is recorded by lifecycle discovery.
        let token = crate::session_profiles::prepare(profile)?;
        let environment = format!("{}={token}", crate::session_profiles::MARKER);
        let mut command = Vec::with_capacity(
            4 + policy.environment.len() + policy.arguments.len() + arguments.len() + extra.len(),
        );
        policy.append_command(
            &mut command,
            executable.to_str().context("Non-UTF8 provider path")?,
            Some(&environment),
        );
        command.extend(arguments.iter().map(String::as_str));
        let base_len = command.len();
        command.extend_from_slice(extra);
        let mut receipt = self.remember_launch(
            provider.as_str(),
            cwd,
            destination,
            &command,
            base_len,
            None,
        )?;
        receipt.launch_token = Some(token);
        Ok(receipt)
    }

    /// Launch argv directly, sharing the exact placement and background semantics
    /// of provider launches. The env prefix guarantees tmux never uses a shell.
    pub(crate) fn launch_command(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        self.launch_command_with_resume(cwd, destination, command, None)
    }

    fn launch_command_with_resume(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
        resume: Option<&ResumeGuard>,
    ) -> Result<LaunchReceipt> {
        let project = self.launch_project(&destination)?;
        let guard = self.master_guard(&project)?;
        if let Some(guard) = &guard {
            return self.launch_master_command_with_resume(
                guard,
                &project,
                cwd,
                destination,
                command,
                resume,
            );
        }
        validate_launch(cwd, command)?;
        if let Some(resume) = resume {
            resume.claim()?;
        }
        self.launch_command_unchecked(cwd, destination, command)
    }

    fn master_guard(&self, project: &str) -> Result<Option<crate::master_start::Guard>> {
        if crate::master_start::project(&self.socket)? == Some(project) {
            Ok(Some(crate::master_start::Guard::acquire(
                &self.socket,
                project,
            )?))
        } else {
            Ok(None)
        }
    }

    fn launch_project(&self, destination: &LaunchDestination<'_>) -> Result<String> {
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
                    crate::history::server_identity(current.trim()) == *server,
                    "Selected tmux server changed; refresh session discovery"
                );
                let panes = self.panes()?;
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

    /// Caller already holds the shared durable lock (automatic startup uses
    /// this entry point to avoid acquiring the same lock twice).
    pub(crate) fn launch_master_command(
        &self,
        guard: &crate::master_start::Guard,
        project: &str,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        self.launch_master_command_with_resume(guard, project, cwd, destination, command, None)
    }

    fn launch_master_command_with_resume(
        &self,
        guard: &crate::master_start::Guard,
        project: &str,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
        resume: Option<&ResumeGuard>,
    ) -> Result<LaunchReceipt> {
        validate_launch(cwd, command)?;
        ensure!(
            self.launch_project(&destination)? == project,
            "Master launch destination changed"
        );
        self.ensure_master_absent(project)?;
        guard.claim(project)?;
        if let Some(resume) = resume {
            resume.claim()?;
        }
        let receipt = self.launch_command_unchecked(cwd, destination, command)?;
        let master = self.master_receipt(&receipt.location())?;
        ensure!(
            master.server == receipt.server_key,
            "Master server changed after launch; do not replay"
        );
        guard.record(&master)?;
        Ok(receipt)
    }

    pub(crate) fn ensure_master_absent(&self, project: &str) -> Result<()> {
        let mut panes = self.panes()?;
        crate::codex::Monitor::default().refresh(&mut panes);
        let processes = crate::codex::processes();
        ensure!(
            processes.contains_key(&std::process::id()),
            "Master process discovery unavailable; refusing launch"
        );
        ensure_master_panes_absent(project, panes.iter(), &processes)
    }

    pub(crate) fn master_receipt(
        &self,
        location: &TerminalRef,
    ) -> Result<crate::master_start::Receipt> {
        let physical = location.tmux()?;
        let server = location.server.clone();
        let panes = physical.raw_panes()?;
        let pane = panes
            .iter()
            .find(|pane| !pane.dead && pane.location() == *location)
            .context("Master launch target disappeared; startup is uncertain")?;
        let pane_start = crate::codex::process_start(pane.pid);
        ensure!(
            !server.is_empty() && !pane_start.is_empty(),
            "Master pane process identity unavailable"
        );
        Ok(crate::master_start::Receipt {
            target: location.target.clone(),
            server,
            pane_pid: pane.pid,
            pane_start,
        })
    }

    /// Observation may settle only the exact recorded launch after its provider
    /// has a ready conversation. Contention or errors keep the durable fence;
    /// discovery must never adopt a different process or replay a launch.
    pub(crate) fn observe_master_start(&self, _server: &str, panes: &[Pane]) {
        let Ok(Some(project)) = crate::master_start::project(&self.socket) else {
            return;
        };
        let mut agents = panes
            .iter()
            .filter(|pane| !pane.dead && pane.project() == project)
            .flat_map(|pane| pane.agents.iter().map(move |agent| (pane, agent)));
        let Some((pane, agent)) = agents.next() else {
            return;
        };
        if agents.next().is_some()
            || agent.session_id.is_empty()
            || agent.question_pending
            || !matches!(
                agent.state,
                crate::codex::State::Input | crate::codex::State::Idle
            )
            || crate::codex::process_start(agent.pid).is_empty()
        {
            return;
        }
        let Ok(guard) = crate::master_start::Guard::acquire(&self.socket, project) else {
            return;
        };
        if !guard.pending().unwrap_or(true) {
            return;
        }
        if let Ok(receipt) = self.master_receipt(&pane.location())
            && receipt.server == pane.server
            && receipt.pane_pid == pane.pid
        {
            let _ = guard.confirm(&receipt);
        }
    }

    fn launch_command_unchecked(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        let project = self.launch_project(&destination)?;
        crate::managed::launch(self, cwd, &project, &destination, command)
    }

    pub fn popup(
        &self,
        client: &str,
        config: Option<&std::path::Path>,
        focus: Option<crate::config::Focus>,
    ) -> Result<()> {
        let executable = std::env::current_exe()?;
        let executable = executable.to_string_lossy();
        let socket = self.socket.to_string_lossy();
        let config = config.map(|path| path.to_string_lossy());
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
            " Muxscope ",
            "--",
            &executable,
            "--socket",
            &socket,
            "--client",
            client,
        ];
        if let Some(path) = &config {
            args.extend(["--config", path]);
        }
        if let Some(focus) = focus {
            args.extend(["--focus", focus.argument()]);
        }
        self.call(&args)?;
        Ok(())
    }
}

fn validate_launch(cwd: &str, command: &[&str]) -> Result<()> {
    ensure!(
        Path::new(cwd).is_absolute()
            && Path::new(cwd).is_dir()
            && !cwd.chars().any(char::is_control),
        "cwd must be an existing absolute directory"
    );
    ensure!(
        !command.is_empty()
            && !command[0].is_empty()
            && command.iter().all(|arg| !arg.contains('\0')),
        "Launch command must be nonempty argv without NUL bytes"
    );
    Ok(())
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

/// Switch to the configured project's selected terminal without choosing an agent.
/// The exact pane running the Master agent, never merely the project's
/// selected terminal. A linked pane prefers its membership in the project session.
/// Pane IDs, newest first, recorded by the focus hooks in `integrations/tmux.conf`.
const FOCUS_OPTION: &str = "@muxscope-focus";

/// The most recently focused other live agent, else the first other agent in
/// HUD order; `None` when no other agent is running.
fn previous_agent(panes: &[Pane], recent: &str, current: &str) -> Option<TerminalRef> {
    recent
        .split_whitespace()
        .filter(|id| *id != current)
        .find_map(|id| {
            panes
                .iter()
                .find(|pane| pane.id == id && !pane.dead && !pane.agents.is_empty())
        })
        .or_else(|| {
            crate::codex::ranked_agents(panes, usize::MAX)
                .into_iter()
                .map(|item| item.pane)
                .find(|pane| pane.id != current)
        })
        .map(Pane::location)
}

fn master_target(panes: &[Pane], project: &str) -> Result<TerminalRef> {
    let candidates: Vec<_> = panes
        .iter()
        .filter(|pane| !pane.dead && pane.project() == project && !pane.agents.is_empty())
        .collect();
    let first = candidates
        .iter()
        .find(|pane| pane.session_name == project)
        .or_else(|| candidates.first())
        .with_context(|| format!("The Master agent is not running in project {project:?}"))?;
    ensure!(
        candidates
            .iter()
            .all(|pane| pane.server == first.server && pane.id == first.id),
        "Master project {project:?} has multiple agent terminals"
    );
    Ok(first.location())
}

/// A snapshot agent is authoritative even when tmux reports a shell. Without
/// an agent identity, only a verified empty shell is safe: a child or non-shell
/// root can be a provider still starting, or one whose identity was lost.
pub(crate) fn ensure_master_panes_absent<'a>(
    project: &str,
    panes: impl Iterator<Item = &'a Pane>,
    processes: &std::collections::HashMap<u32, (u32, String)>,
) -> Result<()> {
    for pane in panes.filter(|pane| pane.project() == project && !pane.dead) {
        ensure!(
            pane.agents.is_empty(),
            "Master project {project} already has a live agent in {}; use the current Master rather than launching or restoring another conversation",
            pane.id
        );
        let (_, command) = processes
            .get(&pane.pid)
            .context("Master pane process identity unavailable; inspect it before retrying")?;
        ensure!(
            is_shell(command) && !processes.values().any(|(parent, _)| *parent == pane.pid),
            "Master project {project} has a live or unidentified process in {}; inspect the current Master before launching or restoring another conversation",
            pane.id
        );
    }
    Ok(())
}

fn exact_id(value: &str, prefix: char) -> bool {
    value
        .strip_prefix(prefix)
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
}

fn recover_metadata(entry: &mut crate::history::Entry) -> Result<()> {
    let provider = Provider::parse(&entry.provider);
    if provider == Some(Provider::Claude) {
        return crate::providers::claude::recover_metadata(entry);
    }
    let Some(provider) =
        provider.filter(|provider| matches!(provider, Provider::Omp | Provider::Codex))
    else {
        return Ok(());
    };
    if !entry.cwd.is_empty() {
        return Ok(());
    }
    if !entry.session_file.is_empty() {
        if let Some((id, cwd)) =
            session_metadata(Path::new(&entry.session_file), provider, &entry.session_id)
        {
            entry.session_id = id;
            entry.cwd = cwd;
        }
        return Ok(());
    }
    let roots = session_roots(provider);
    if let Some((path, cwd)) = find_session_metadata(&roots, provider, &entry.session_id)? {
        entry.cwd = cwd;
        entry.session_file = path.to_string_lossy().into_owned();
    }
    Ok(())
}

pub(crate) fn resolve_session_file(
    provider: Provider,
    id: &str,
    hint: Option<&Path>,
) -> Result<Option<PathBuf>> {
    ensure!(
        crate::providers::supports_transcripts(provider),
        "Unsupported transcript provider: {provider}"
    );
    crate::providers::ensure_session_id(provider, id)?;
    if let Some(path) = hint {
        ensure!(
            path.is_absolute() && !path.to_string_lossy().chars().any(char::is_control),
            "Transcript path is not safe"
        );
        let path = fs::canonicalize(path).context("Transcript file is unavailable")?;
        ensure!(path.is_file(), "Transcript file is unavailable");
        ensure!(
            session_metadata(&path, provider, id).is_some(),
            "Transcript header does not match this conversation"
        );
        return Ok(Some(path));
    }
    find_session_metadata(&session_roots(provider), provider, id)
        .map(|found| found.map(|(path, _)| path))
}

pub(crate) fn find_session_metadata(
    roots: &[PathBuf],
    provider: Provider,
    id: &str,
) -> Result<Option<(PathBuf, String)>> {
    let layout = crate::providers::session_layout(provider, id);
    let Some(layout) = layout.filter(|_| crate::providers::supports_transcripts(provider)) else {
        bail!("Unsupported transcript provider");
    };
    crate::providers::ensure_session_id(provider, id)?;
    let mut pending: Vec<_> = roots.iter().map(|root| (root.clone(), 0)).collect();
    let mut remaining = 50_000usize;
    let mut found: Option<(PathBuf, String)> = None;
    while let Some((directory, depth)) = pending.pop() {
        let Ok(files) = fs::read_dir(directory) else {
            continue;
        };
        for file in files.flatten() {
            ensure!(
                remaining > 0,
                "Too many session files to recover this history safely"
            );
            remaining -= 1;
            let Ok(kind) = file.file_type() else { continue };
            if kind.is_dir() && layout.descends(depth, &file.file_name()) {
                pending.push((file.path(), depth + 1));
            } else if kind.is_file()
                && file
                    .file_name()
                    .to_str()
                    .is_some_and(|name| layout.matches_file(name))
            {
                let Some((_, cwd)) = session_metadata(&file.path(), provider, id) else {
                    continue;
                };
                let path = fs::canonicalize(file.path())?;
                if let Some((previous, _)) = &found {
                    ensure!(
                        *previous == path,
                        "Multiple files match this exact conversation; cannot choose a saved session safely"
                    );
                } else {
                    found = Some((path, cwd));
                }
            }
        }
    }
    Ok(found)
}

pub(crate) fn provider_executable(provider: Provider, cwd: &Path) -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            let candidate = cwd.join(directory).join(provider.as_str());
            if candidate.metadata().is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            }) {
                return Ok(candidate);
            }
        }
    }
    bail!("The {provider} executable is not available in PATH")
}

/// The tmux pane a hook process runs in: server, session, and pane.
pub(crate) fn hook_placement() -> Option<(String, String, String)> {
    let tmux = std::env::var("TMUX").ok()?;
    let pane = std::env::var("TMUX_PANE").ok()?;
    let (server, session) = tmux.rsplit_once(',')?;
    let server = crate::history::server_identity(server);
    (!server.is_empty()).then(|| (server, format!("${session}"), pane))
}

/// Fill a hook's project, tab, and managed ownership from its exact pane.
pub(crate) fn label_hook_pane(entry: &mut crate::history::Entry) {
    let Some((socket, ..)) = crate::history::server_parts(&entry.server) else {
        return;
    };
    let tmux = Tmux {
        socket: socket.into(),
    };
    let target = format!("{}:.{}", entry.tmux_session, entry.pane);
    if let Ok(location) = tmux.call(&[
        "display-message",
        "-p",
        "-t",
        &target,
        "#{session_id}\x1f#{pane_id}\x1f#{session_name}\x1f#{window_index}: #{window_name}\x1f#{pane_pid}\x1f#{@muxscope_agents}\x1f#{@muxscope_launch}",
    ]) {
        let mut fields = location.trim_end_matches('\n').split('\x1f');
        if fields.next() == Some(entry.tmux_session.as_str())
            && fields.next() == Some(entry.pane.as_str())
            && let (Some(project), Some(tab)) = (fields.next(), fields.next())
        {
            entry.project = project.into();
            entry.tab = tab.into();
            if let (Some(root), Some(owner), Some(metadata)) =
                (fields.next(), fields.next(), fields.next())
                && root.parse::<u32>().ok() == Some(entry.pid)
                && !entry.process_start.is_empty()
                && crate::codex::process_start(entry.pid) == entry.process_start
            {
                entry.managed = crate::managed::project(owner, metadata, entry.pid).is_some();
            }
        }
    }
    // A delayed hook may belong to a previous process or conversation in
    // this pane. Never attribute the pane's current OSC title to it.
}

/// Typed input pinned to one tmux pane's exact process.
struct PinnedPane {
    tmux: Tmux,
    target: crate::input::Target,
}

impl crate::host::Input for PinnedPane {
    fn submit(&self, text: &str) -> Result<()> {
        self.target.submit(&self.tmux, text)
    }

    fn key(&self, key: crossterm::event::KeyEvent) -> Result<()> {
        self.target.key(&self.tmux, key)
    }
}

impl crate::host::Host for Tmux {
    fn socket(&self) -> &Path {
        &self.socket
    }

    fn server_key(&self) -> Result<String> {
        Tmux::server_key(self)
    }

    fn panes(&self) -> Result<Vec<Pane>> {
        Tmux::panes(self)
    }

    fn observe_master_start(&self, server: &str, panes: &[Pane]) {
        Tmux::observe_master_start(self, server, panes)
    }

    fn sessions(&self) -> Result<(String, Vec<crate::host::Session>)> {
        if !self.server_running()? {
            return Ok((Tmux::server_key(self)?, Vec::new()));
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
            sessions.push(crate::host::Session {
                id: fields[0].to_owned(),
                name: fields[1].to_owned(),
                cwd: fields[2].to_owned(),
                attached_clients: fields[3].parse()?,
                activity: fields[4].parse()?,
            });
        }
        Ok((crate::history::server_identity(current.trim()), sessions))
    }

    fn capture(&self, pane: &Pane, lines: u32) -> Result<String> {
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

    fn pane_viewers(&self, pane: &Pane) -> Result<String> {
        Tmux::pane_viewers(self, pane)
    }

    fn input_revision(&self, server: &str, pane: &str) -> Result<String> {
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

    fn input_revisions(&self) -> String {
        self.call(&[
            "list-panes",
            "-a",
            "-F",
            "#{pane_id} #{@muxscope_input_revision}",
        ])
        .unwrap_or_default()
    }

    fn pin(&self, pane: &Pane) -> Result<Box<dyn crate::host::Input>> {
        Ok(Box::new(PinnedPane {
            tmux: self.clone(),
            target: crate::input::Target::new(pane)?,
        }))
    }

    fn launch_agent(
        &self,
        provider: Provider,
        cwd: &str,
        destination: LaunchDestination<'_>,
        arguments: &[&str],
    ) -> Result<LaunchReceipt> {
        Tmux::launch_agent(self, provider, cwd, destination, arguments)
    }

    fn launch_profile(
        &self,
        provider: Provider,
        cwd: &str,
        destination: LaunchDestination<'_>,
        profile: &crate::session_profiles::Profile,
        arguments: &[&str],
    ) -> Result<LaunchReceipt> {
        Tmux::launch_profile(self, provider, cwd, destination, profile, arguments)
    }

    fn schedule_launch(
        &self,
        provider: Provider,
        cwd: &str,
        session: &str,
        arguments: &[&str],
        session_id: Option<&str>,
    ) -> Result<LaunchReceipt> {
        Tmux::schedule_launch(self, provider, cwd, session, arguments, session_id)
    }

    fn launch_command(
        &self,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        Tmux::launch_command(self, cwd, destination, command)
    }

    fn launch_master_command(
        &self,
        guard: &crate::master_start::Guard,
        project: &str,
        cwd: &str,
        destination: LaunchDestination<'_>,
        command: &[&str],
    ) -> Result<LaunchReceipt> {
        Tmux::launch_master_command(self, guard, project, cwd, destination, command)
    }

    fn master_receipt(&self, location: &TerminalRef) -> Result<crate::master_start::Receipt> {
        Tmux::master_receipt(self, location)
    }

    fn restore(&self, entry: &crate::history::Entry) -> Result<LaunchReceipt> {
        Tmux::restore(self, entry)
    }

    fn validate_idle_restore(
        &self,
        entry: &crate::history::Entry,
        pane_pid: u32,
        pane_start: &str,
        persist: bool,
    ) -> Result<()> {
        Tmux::validate_idle_restore(self, entry, pane_pid, pane_start, persist)
    }
}

#[cfg(test)]
fn parse_pane(line: &str) -> Result<Pane> {
    let p: Vec<_> = line.split('\x1f').collect();
    parse_pane_fields(&p)
}

fn parse_pane_fields(p: &[&str]) -> Result<Pane> {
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
            crate::managed::project(p[16], p[17], pid).map(|_| p[1].to_owned())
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn panes() -> Vec<Pane> {
        (0..3)
            .map(|i| Pane {
                server: "test,1".into(),
                session: "$1".into(),
                session_name: "project".into(),
                managed_project: None,
                attached: true,
                activity: 1,
                window: format!("@{}", i / 2),
                window_index: i / 2,
                window_name: format!("tab {}", i / 2),
                window_active: i == 0,
                id: format!("%{i}"),
                index: i % 2,
                active: i % 2 == 0,
                pid: 100 + i,
                command: "fish".into(),
                title: "Terminal title".into(),
                cwd: "/tmp/project".into(),
                dead: false,
                agents: vec![],
            })
            .collect()
    }

    use crate::providers::session_metadata_file;
    use muxscope_protocol::Provider;

    const CLAUDE_ID: &str = "977e0895-9d0d-429f-976b-2241cf573f0a";

    fn claude_record(cwd: &Path) -> serde_json::Value {
        serde_json::json!({
            "type":"user", "sessionId":CLAUDE_ID, "isSidechain":false,
            "cwd":cwd, "uuid":"message", "parentUuid":null,
            "message":{"role":"user","content":"synthetic"}
        })
    }

    #[test]
    fn claude_metadata_skips_native_prefix_and_rejects_untrusted_roots() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(format!("{CLAUDE_ID}.jsonl"));
        let root = claude_record(dir.path());
        let prefix = format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            serde_json::json!({"type":"last-prompt","sessionId":CLAUDE_ID,"lastPrompt":"not identity"}),
            serde_json::json!({"type":"agent-name","sessionId":CLAUDE_ID,"agentName":"Named fixture"}),
            serde_json::json!({"type":"queue-operation","sessionId":CLAUDE_ID}),
            serde_json::json!({"type":"summary","summary":"not identity"}),
            serde_json::json!({"type":"mode","sessionId":CLAUDE_ID}),
            serde_json::json!({"type":"permission-mode","sessionId":CLAUDE_ID}),
            serde_json::json!({"type":"atis-latch","sessionId":CLAUDE_ID}),
            serde_json::json!({"type":"system","subtype":"local_command","sessionId":CLAUDE_ID,
                "isSidechain":false,"cwd":dir.path(),"uuid":"local-menu"}),
            serde_json::json!({"type":"attachment","sessionId":CLAUDE_ID,
                "isSidechain":false,"cwd":dir.path(),"uuid":"native-attachment"}),
            serde_json::json!({"type":"file-history-snapshot","messageId":"not session identity"})
        );
        fs::write(&path, format!("{prefix}{root}\n")).unwrap();
        assert_eq!(
            session_metadata(&path, Provider::Claude, CLAUDE_ID),
            Some((CLAUDE_ID.into(), dir.path().to_string_lossy().into_owned()))
        );
        for (field, value) in [
            (
                "sessionId",
                serde_json::json!("11111111-1111-4111-8111-111111111111"),
            ),
            ("isSidechain", serde_json::json!(true)),
            ("isSidechain", serde_json::Value::Null),
            ("cwd", serde_json::json!("relative")),
            ("cwd", serde_json::json!("/tmp/control\n")),
        ] {
            let mut invalid = root.clone();
            invalid[field] = value;
            fs::write(&path, format!("{prefix}{invalid}\n{root}\n")).unwrap();
            assert!(
                session_metadata(&path, Provider::Claude, CLAUDE_ID).is_none(),
                "{field}"
            );
        }
        for contents in [
            format!("{prefix}{root}"),
            format!("{{malformed}}\n{root}\n"),
            format!(
                "{}\n{root}\n",
                serde_json::json!({"type":"queue-operation","sessionId":"11111111-1111-4111-8111-111111111111"})
            ),
            format!("{}{root}\n", "{\"type\":\"summary\"}\n".repeat(256)),
            format!(
                "{{\"type\":\"summary\",\"summary\":\"{}\"}}\n{root}\n",
                "x".repeat(2 * 1024 * 1024)
            ),
        ] {
            fs::write(&path, contents).unwrap();
            assert!(session_metadata(&path, Provider::Claude, CLAUDE_ID).is_none());
        }
    }

    #[test]
    fn claude_discovery_requires_exact_root_filename_and_unambiguous_identity() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("encoded-project");
        let subagents = project.join(CLAUDE_ID).join("subagents");
        fs::create_dir_all(&subagents).unwrap();
        let record = format!("{}\n", claude_record(dir.path()));
        let nested = subagents.join(format!("{CLAUDE_ID}.jsonl"));
        fs::write(&nested, &record).unwrap();
        fs::write(project.join(format!("prefix-{CLAUDE_ID}.jsonl")), &record).unwrap();
        let roots = [dir.path().to_owned()];
        assert!(
            find_session_metadata(&roots, Provider::Claude, CLAUDE_ID)
                .unwrap()
                .is_none()
        );
        assert!(resolve_session_file(Provider::Claude, CLAUDE_ID, Some(&nested)).is_err());
        let exact = project.join(format!("{CLAUDE_ID}.jsonl"));
        fs::write(&exact, &record).unwrap();
        assert_eq!(
            find_session_metadata(&roots, Provider::Claude, CLAUDE_ID)
                .unwrap()
                .unwrap()
                .0,
            exact
        );
        assert!(find_session_metadata(&roots, Provider::Claude, "not-a-uuid").is_err());
        let copy = dir.path().join("other-project");
        fs::create_dir(&copy).unwrap();
        fs::write(copy.join(format!("{CLAUDE_ID}.jsonl")), record).unwrap();
        assert!(find_session_metadata(&roots, Provider::Claude, CLAUDE_ID).is_err());
    }

    #[test]
    fn claude_restore_requires_matching_persisted_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(format!("{CLAUDE_ID}.jsonl"));
        fs::write(&path, format!("{}\n", claude_record(dir.path()))).unwrap();
        let mut entry = exited_entry(dir.path());
        entry.provider = "claude".into();
        entry.session_id = CLAUDE_ID.into();
        entry.session_file = path.to_string_lossy().into_owned();
        entry.cwd.clear();
        recover_metadata(&mut entry).unwrap();
        assert_eq!(entry.cwd, dir.path().to_string_lossy());
        let saved = SavedLaunch {
            provider: entry.provider.clone(),
            cwd: entry.cwd.clone(),
            session: Some(entry.session_id.clone()),
            command: vec![
                "env".into(),
                "--".into(),
                "CLAUDE_CONFIG_DIR=/isolated fixture".into(),
                std::env::current_exe()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                "--model".into(),
                "fixture-model".into(),
            ],
        };
        let launch_path = dir.path().join("saved-launch.json");
        save_launch_value(&launch_path, &saved).unwrap();
        let restored = read_private_json::<SavedLaunch>(&launch_path)
            .unwrap()
            .unwrap();
        restored.validate(&entry).unwrap();
        let original = entry.clone();
        entry.cwd = "/".into();
        assert!(recover_metadata(&mut entry).is_err());
        assert_eq!(entry.cwd, "/");
        assert!(restored.validate(&entry).is_err());
        assert!(resume_arguments(&entry).is_err());
        entry = original;
        fs::write(&path, "{\"type\":\"queue-operation\"}\n").unwrap();
        assert!(resume_arguments(&entry).is_err());
        assert!(recover_metadata(&mut entry).is_err());
    }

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
            "start": crate::codex::process_start(std::process::id()),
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
        let pane = parse_pane_fields(&fields).unwrap();
        assert_eq!(pane.managed_project.as_deref(), Some("real-project"));
        assert_eq!(pane.project(), "real-project");
        assert_eq!(pane.location().target, "$1:@2.%3");
        fields[16] = "";
        let ordinary = parse_pane_fields(&fields).unwrap();
        assert!(ordinary.managed_project.is_none());
        assert_eq!(ordinary.project(), "real-project");
        fields[16] = owner;
        fields[17] = "{}";
        assert!(
            parse_pane_fields(&fields)
                .unwrap()
                .managed_project
                .is_none()
        );
    }

    #[test]
    fn resume_fence_serializes_launches_and_retains_unknown_outcomes() {
        let dir = tempfile::tempdir().unwrap();
        let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
        let server = format!("/tmp/test,1,1,{}", boot.trim());
        let first = ResumeGuard::at(dir.path(), "thread").unwrap();
        assert!(ResumeGuard::at(dir.path(), "thread").is_err());
        first.claim().unwrap();
        drop(first);
        assert!(ResumeGuard::at(dir.path(), "thread").is_err());
        let receipt = crate::master_start::Receipt {
            target: "$1:@1.%1".into(),
            server: server.clone(),
            pane_pid: std::process::id(),
            pane_start: crate::codex::process_start(std::process::id()),
        };
        let path = dir.path().join("thread.json");
        save_launch_value(
            &path,
            &ResumeIntent {
                receipt: Some(receipt),
            },
        )
        .unwrap();
        assert!(ResumeGuard::at(dir.path(), "thread").is_err());
        save_launch_value(
            &path,
            &ResumeIntent {
                receipt: Some(crate::master_start::Receipt {
                    target: "$1:@1.%1".into(),
                    server,
                    pane_pid: u32::MAX,
                    pane_start: "1".into(),
                }),
            },
        )
        .unwrap();
        let recovered = ResumeGuard::at(dir.path(), "thread").unwrap();
        recovered.claim().unwrap();
        drop(recovered);
        assert!(ResumeGuard::at(dir.path(), "thread").is_err());
    }

    #[test]
    fn rejected_launch_does_not_consume_resume() {
        let dir = tempfile::tempdir().unwrap();
        let guard = ResumeGuard::at(dir.path(), "thread").unwrap();
        let tmux = Tmux {
            socket: dir.path().join("unused.sock"),
        };
        let error = tmux
            .launch_command_with_resume(
                dir.path().join("missing").to_str().unwrap(),
                LaunchDestination::New {
                    name: "owned-rejected-resume",
                },
                &["sleep", "300"],
                Some(&guard),
            )
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("cwd must be an existing absolute directory")
        );
        drop(guard);
        assert!(ResumeGuard::at(dir.path(), "thread").is_ok());
    }

    #[test]
    fn saved_profile_cannot_be_missing_or_substituted() {
        let profile = crate::session_profiles::Profile {
            name: "restricted".into(),
            tools: Some(vec![]),
            ..Default::default()
        };
        let saved = SavedLaunch {
            provider: "omp".into(),
            cwd: "/tmp".into(),
            session: Some("thread".into()),
            command: vec![
                "env".into(),
                "--".into(),
                format!("{}=original", crate::session_profiles::MARKER),
                "/bin/omp".into(),
                "--no-tools".into(),
            ],
        };
        saved
            .validate_profile(Some(("original".into(), profile.clone())))
            .unwrap();
        assert!(saved.validate_profile(None).is_err());
        assert!(
            saved
                .validate_profile(Some(("other".into(), profile.clone())))
                .is_err()
        );
        let changed = crate::session_profiles::Profile {
            tools: Some(vec!["bash".into()]),
            ..profile
        };
        assert!(
            saved
                .validate_profile(Some(("original".into(), changed)))
                .is_err()
        );
    }

    #[test]
    fn saved_launch_rejects_corruption_symlinks_and_conversation_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("launch.json");
        let mut entry = exited_entry(dir.path());
        let saved = SavedLaunch {
            provider: entry.provider.clone(),
            cwd: entry.cwd.clone(),
            session: Some(entry.session_id.clone()),
            command: vec![std::env::current_exe().unwrap().to_str().unwrap().into()],
        };
        save_launch_value(&path, &saved).unwrap();
        let restored = read_private_json::<SavedLaunch>(&path).unwrap().unwrap();
        restored.validate(&entry).unwrap();
        entry.session_id = "other".into();
        assert!(restored.validate(&entry).is_err());
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(read_private_json::<SavedLaunch>(&link).is_err());
        fs::write(&path, b"{").unwrap();
        assert!(read_private_json::<SavedLaunch>(&path).is_err());
    }

    fn master_pane() -> Pane {
        parse_pane(
            &[
                "$1",
                "configured-master",
                "0",
                "0",
                "@1",
                "0",
                "Master",
                "1",
                "%1",
                "0",
                "1",
                "100",
                "fish",
                "/tmp",
                "0",
                "Master",
            ]
            .join("\x1f"),
        )
        .unwrap()
    }

    #[test]
    fn master_focus_targets_the_master_agent_not_the_selected_terminal() {
        let agent = Agent {
            provider: Provider::Claude,
            title: "Existing Master".into(),
            pid: 100,
            session_id: "master-thread".into(),
            state: crate::codex::State::Running,
            detail: String::new(),
            updated_ms: 1,
            source: "hook".into(),
            question_pending: false,
            cwd: String::new(),
        };
        let mut shell = master_pane();
        shell.active = true;
        shell.window_active = true;
        assert!(master_target(&[shell.clone()], "configured-master").is_err());
        let mut master = shell.clone();
        master.id = "%9".into();
        master.window = "@9".into();
        master.managed_project = Some("configured-master".into());
        master.active = false;
        master.window_active = false;
        master.agents.push(agent);
        let panes = [shell.clone(), master.clone()];
        assert_eq!(
            master_target(&panes, "configured-master").unwrap(),
            master.location()
        );
        assert!(master_target(&panes, "other").is_err());
        // A linked membership of the same pane is the same Master.
        let mut linked = master.clone();
        linked.session = "$2".into();
        linked.session_name = "elsewhere".into();
        assert_eq!(
            master_target(&[linked.clone(), master.clone()], "configured-master").unwrap(),
            master.location()
        );
        let mut second = master.clone();
        second.id = "%10".into();
        assert!(master_target(&[master.clone(), second], "configured-master").is_err());
        master.dead = true;
        assert!(master_target(&[shell, master], "configured-master").is_err());
    }

    #[test]
    fn previous_agent_prefers_recent_focus_then_hud_order() {
        let agent = Agent {
            provider: Provider::Codex,
            title: "agent".into(),
            pid: 100,
            session_id: "thread".into(),
            state: crate::codex::State::Idle,
            detail: String::new(),
            updated_ms: 1,
            source: "hook".into(),
            question_pending: false,
            cwd: String::new(),
        };
        let pane = |id: &str, agent: Option<&Agent>| {
            let mut pane = master_pane();
            pane.id = id.into();
            pane.agents.extend(agent.cloned().map(|mut agent| {
                agent.pid = id[1..].parse().unwrap();
                agent
            }));
            pane
        };
        let current = pane("%1", Some(&agent));
        let shell = pane("%2", None);
        let mut gone = pane("%3", Some(&agent));
        gone.dead = true;
        let previous = pane("%4", Some(&agent));
        let older = pane("%5", Some(&agent));
        let panes = [current, shell, gone, previous.clone(), older];
        let recent = "%1 %2 %1 %3 %9 %4 %5 %4";
        assert_eq!(
            previous_agent(&panes, recent, "%1"),
            Some(previous.location())
        );
        // From a shell, the most recent agent is the current one's pane.
        assert_eq!(
            previous_agent(&panes, recent, "%2"),
            Some(panes[0].location())
        );
        // Without a recorded one, the first other agent in HUD order.
        assert!(
            previous_agent(&panes, "%1 %2", "%1")
                .is_some_and(|target| target != panes[0].location())
        );
        assert_eq!(previous_agent(&panes[..1], "", "%1"), None);
    }

    #[test]
    fn real_session_controls_grouping_and_master_guard() {
        let mut pane = master_pane();
        pane.managed_project = Some("old-project-name".into());
        assert_eq!(pane.project(), "configured-master");
        assert_eq!(
            format!("{}:{}.{}", pane.session, pane.window, pane.id),
            "$1:@1.%1"
        );
        let processes = [(100, (1, "omp".into()))].into();
        assert!(
            ensure_master_panes_absent("configured-master", [&pane].into_iter(), &processes)
                .is_err()
        );
        assert!(
            ensure_master_panes_absent("different-project", [&pane].into_iter(), &processes)
                .is_ok()
        );
        pane.session_name = "renamed-project".into();
        assert_eq!(pane.project(), "renamed-project");
        assert!(
            ensure_master_panes_absent("configured-master", [&pane].into_iter(), &processes)
                .is_ok()
        );
    }

    #[test]
    fn master_launch_and_old_restore_reject_live_nested_replacement() {
        let mut pane = master_pane();
        pane.agents.push(Agent {
            provider: Provider::Omp,
            title: "Master".into(),
            pid: 102,
            session_id: "replacement-conversation".into(),
            state: crate::codex::State::Input,
            question_pending: false,
            detail: String::new(),
            updated_ms: 0,
            source: "hook".into(),
            cwd: String::new(),
        });
        let processes = [
            (100, (1, "fish".into())),
            (101, (100, "fish".into())),
            (102, (101, "omp".into())),
        ]
        .into();
        let error =
            ensure_master_panes_absent("configured-master", [&pane].into_iter(), &processes)
                .unwrap_err()
                .to_string();
        assert!(error.contains("already has a live agent"));
        assert!(
            ensure_master_panes_absent(
                "configured-master",
                [&pane].into_iter(),
                &Default::default()
            )
            .is_err()
        );
    }

    #[test]
    fn master_process_only_and_starting_children_block_launch() {
        let pane = master_pane();
        for processes in [
            [(100, (1, "omp".into()))].into(),
            [
                (100, (1, "fish".into())),
                (101, (100, "fish".into())),
                (102, (101, "omp".into())),
            ]
            .into(),
            [(100, (1, "fish".into())), (101, (100, "env".into()))].into(),
            std::collections::HashMap::new(),
        ] {
            assert!(
                ensure_master_panes_absent("configured-master", [&pane].into_iter(), &processes)
                    .is_err()
            );
        }
    }

    #[test]
    fn master_absence_allows_empty_shell_dead_pane_and_ordinary_projects() {
        let mut pane = master_pane();
        let processes = [(100, (1, "fish".into()))].into();
        assert!(
            ensure_master_panes_absent("configured-master", [&pane].into_iter(), &processes)
                .is_ok()
        );
        pane.dead = true;
        assert!(
            ensure_master_panes_absent(
                "configured-master",
                [&pane].into_iter(),
                &Default::default()
            )
            .is_ok()
        );
        pane.dead = false;
        pane.session_name = "ordinary-workers".into();
        assert!(
            ensure_master_panes_absent(
                "configured-master",
                [&pane].into_iter(),
                &Default::default()
            )
            .is_ok()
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
        let p = parse_pane(&line).unwrap();
        assert_eq!(p.window_name, "a: 'tab'");
        assert_eq!(p.cwd, "/tmp/a b/it's");
    }

    #[test]
    fn a_dead_pane_may_have_no_pid() {
        let pane = |pid: &str, dead: &str| {
            parse_pane(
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

    fn exited_entry(cwd: &Path) -> crate::history::Entry {
        crate::history::Entry {
            server: "fixture".into(),
            boot: muxscope_ui_common::process::boot_id().into(),
            managed: false,
            pane: "%1".into(),
            tmux_session: "$1".into(),
            provider: "codex".into(),
            pid: u32::MAX,
            process_start: "1".into(),
            session_id: "thread-123".into(),
            session_profile_id: None,
            cwd: cwd.to_string_lossy().into_owned(),
            session_file: String::new(),
            exited: true,
            state: crate::codex::State::Idle,
            activity: None,
            detail: String::new(),
            updated_ms: 0,
            title: String::new(),
            project: String::new(),
            tab: String::new(),
        }
    }

    #[test]
    fn unsafe_resume_values_are_rejected_without_a_shell_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let mut entry = exited_entry(dir.path());
        for id in [
            "",
            "--last",
            ";",
            "thread;new-session",
            "thread\nother",
            "/tmp/thread",
        ] {
            entry.session_id = id.into();
            assert!(resume_arguments(&entry).is_err(), "{id:?}");
        }
        entry.session_id = "thread-123".into();
        entry.cwd = dir.path().join("missing").to_string_lossy().into_owned();
        assert!(resume_arguments(&entry).is_err());
        entry.cwd = dir.path().to_string_lossy().into_owned();
        entry.provider = "unknown".into();
        assert!(resume_arguments(&entry).is_err());
    }

    #[test]
    fn stale_exited_flag_cannot_resume_a_live_process() {
        let dir = tempfile::tempdir().unwrap();
        let mut entry = exited_entry(dir.path());
        entry.pid = std::process::id();
        entry.process_start = crate::codex::process_start(entry.pid);
        assert!(resume_arguments(&entry).is_err());
        // An old lifetime of this PID remains eligible, not the current process.
        entry.process_start = "0".into();
        assert_eq!(resume_arguments(&entry).unwrap(), ["resume", "thread-123"]);
        entry.exited = false;
        assert!(resume_arguments(&entry).is_err());
    }

    #[test]
    fn omp_uses_the_exact_saved_file_and_never_falls_back_from_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("literal ; 'session'.jsonl");
        std::fs::write(&session, b"").unwrap();
        let mut entry = exited_entry(dir.path());
        entry.provider = "omp".into();
        entry.session_file = session.to_string_lossy().into_owned();
        assert_eq!(
            resume_arguments(&entry).unwrap(),
            ["--resume", &entry.session_file]
        );
        entry.session_id.clear();
        assert_eq!(
            resume_arguments(&entry).unwrap(),
            ["--resume", &entry.session_file]
        );
        std::fs::remove_file(&session).unwrap();
        assert!(resume_arguments(&entry).is_err());
        entry.session_file.clear();
        assert!(resume_arguments(&entry).is_err());
        entry.session_id = "thread-123".into();
        assert_eq!(
            resume_arguments(&entry).unwrap(),
            ["--resume", "thread-123"]
        );
    }

    #[test]
    fn recovery_reads_exact_omp_header_after_title_slot_not_messages() {
        let dir = tempfile::tempdir().unwrap();
        let session = dir.path().join("literal session.jsonl");
        let header = serde_json::json!({"type": "session", "id": "thread-123", "cwd": dir.path()});
        fs::write(&session, format!("{{\"type\":\"title\",\"title\":\"Not an identity\"}}\n{header}\nnot a JSON message\n")).unwrap();
        let mut entry = exited_entry(dir.path());
        entry.provider = "omp".into();
        entry.session_file = session.to_string_lossy().into_owned();
        entry.cwd.clear();
        recover_metadata(&mut entry).unwrap();
        assert_eq!(entry.cwd, dir.path().to_string_lossy());
        assert_eq!(
            resume_arguments(&entry).unwrap(),
            ["--resume", &entry.session_file]
        );
        assert!(session_metadata(&session, Provider::Omp, "different-thread").is_none());
        assert!(session_metadata(&session, Provider::Codex, "thread-123").is_none());
        fs::remove_file(&session).unwrap();
        entry.cwd.clear();
        recover_metadata(&mut entry).unwrap();
        assert!(resume_arguments(&entry).is_err());
    }

    #[test]
    fn session_header_requires_a_complete_record_on_the_opened_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("original.jsonl");
        let exact = serde_json::json!({"type":"session","id":"exact","cwd":dir.path()});
        fs::write(&path, exact.to_string()).unwrap();
        assert!(session_metadata(&path, Provider::Omp, "exact").is_none());
        fs::write(&path, format!("{exact}\n")).unwrap();
        let mut opened = File::open(&path).unwrap();
        let replacement = dir.path().join("replacement.jsonl");
        fs::write(
            &replacement,
            format!(
                "{}\n",
                serde_json::json!({"type":"session","id":"other","cwd":dir.path()})
            ),
        )
        .unwrap();
        fs::rename(replacement, &path).unwrap();
        assert_eq!(
            session_metadata_file(&mut opened, Provider::Omp, "exact"),
            Some(("exact".into(), dir.path().to_string_lossy().into_owned()))
        );
        assert!(session_metadata(&path, Provider::Omp, "exact").is_none());
    }

    #[test]
    fn recovery_requires_exact_header_identity_and_rejects_ambiguous_copies() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sessions/2026/09/13");
        fs::create_dir_all(&root).unwrap();
        let candidate = root.join("rollout-time-thread-123.jsonl");
        let wrong = serde_json::json!({"type": "session_meta", "payload": {"id": "another-thread", "cwd": dir.path()}});
        fs::write(&candidate, format!("{wrong}\n")).unwrap();
        let roots = [dir.path().join("sessions")];
        assert!(
            find_session_metadata(&roots, Provider::Codex, "thread-123")
                .unwrap()
                .is_none()
        );
        let exact = serde_json::json!({"type": "session_meta", "payload": {"id": "thread-123", "cwd": dir.path(), "instructions": "x".repeat(96 * 1024)}});
        fs::write(&candidate, format!("{exact}\nnot a JSON message\n")).unwrap();
        assert_eq!(
            find_session_metadata(&roots, Provider::Codex, "thread-123").unwrap(),
            Some((candidate.clone(), dir.path().to_string_lossy().into_owned()))
        );
        fs::write(
            root.join("rollout-copy-thread-123.jsonl"),
            format!("{exact}\n"),
        )
        .unwrap();
        assert!(find_session_metadata(&roots, Provider::Codex, "thread-123").is_err());
    }
}
