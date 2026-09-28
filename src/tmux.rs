use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

use crate::codex::Agent;

#[derive(Clone, Debug, Serialize)]
pub struct Pane {
    pub session: String,
    pub session_name: String,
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
    fn can_respawn(&self) -> bool {
        if self.dead {
            return true;
        }
        // tmux's foreground command can lag after an agent exits. Inspect the
        // actual root process and reject background/stopped jobs as well.
        let processes = crate::codex::processes();
        if !processes
            .get(&self.pid)
            .is_some_and(|(_, command)| is_shell(command))
        {
            return false;
        }
        !processes.values().any(|(parent, _)| *parent == self.pid)
    }
}

#[derive(Clone)]
pub struct Tmux {
    pub socket: PathBuf,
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

impl Tmux {
    pub fn new(socket: Option<PathBuf>) -> Result<Self> {
        let socket = match socket {
            Some(p) => p,
            None => {
                let output = Command::new("tmux")
                    .args(["display-message", "-p", "#{socket_path}"])
                    .output()
                    .context("tmux is required")?;
                if !output.status.success() {
                    bail!(
                        "No tmux server: {}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                }
                PathBuf::from(String::from_utf8_lossy(&output.stdout).trim())
            }
        };
        Ok(Self { socket })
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
        cmd.arg("-S").arg(&self.socket);
        cmd
    }

    pub fn call(&self, args: &[&str]) -> Result<String> {
        let output = self.command().args(args).output()?;
        if !output.status.success() {
            bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Read launch environment from tmux, not from an MCP process that may
    /// itself be running inside a different native profile. Never persist or
    /// include these values in diagnostics.
    pub(crate) fn launch_environment(
        &self,
        session: Option<&str>,
    ) -> Result<std::collections::BTreeMap<String, String>> {
        if !self.server_running()? {
            ensure!(session.is_none(), "Selected tmux session is unavailable");
            return std::env::vars_os()
                .map(|(key, value)| {
                    Ok((
                        key.into_string()
                            .map_err(|_| anyhow::anyhow!("Non-UTF8 launch environment"))?,
                        value
                            .into_string()
                            .map_err(|_| anyhow::anyhow!("Non-UTF8 launch environment"))?,
                    ))
                })
                .collect();
        }
        if let Some(session) = session {
            ensure!(exact_id(session, '$'), "Invalid exact tmux session ID");
        }
        let identity = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
        let mut environment = std::collections::BTreeMap::new();
        self.environment_scope(None, &mut environment)?;
        if let Some(session) = session {
            self.environment_scope(Some(session), &mut environment)?;
        }
        ensure!(
            identity == self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?,
            "Tmux server changed while reading launch environment"
        );
        Ok(environment)
    }

    fn environment_scope(
        &self,
        session: Option<&str>,
        environment: &mut std::collections::BTreeMap<String, String>,
    ) -> Result<()> {
        let scope = match session {
            Some(session) => vec!["show-environment", "-t", session],
            None => vec!["show-environment", "-g"],
        };
        let output = self.command().args(&scope).output()?;
        ensure!(
            output.status.success(),
            "Cannot read selected tmux launch environment"
        );
        ensure!(
            output.stdout.len() <= 1024 * 1024,
            "Tmux launch environment exceeds size limit"
        );
        let raw = String::from_utf8(output.stdout).context("Non-UTF8 tmux launch environment")?;
        // Enumerate names, then read each value separately: show-environment
        // values may contain literal newlines and '='. Never shell-parse them.
        let names: std::collections::BTreeSet<_> = raw
            .lines()
            .filter_map(|line| {
                let name = line
                    .split_once('=')
                    .map(|(name, _)| name)
                    .or_else(|| line.strip_prefix('-'))?;
                (!name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
                    .then_some(name)
            })
            .collect();
        ensure!(
            names.len() <= 4096,
            "Too many tmux launch environment entries"
        );
        for name in names {
            let output = self.command().args(&scope).arg(name).output()?;
            // A newline in another variable's value may look like a name.
            // Only successful individual lookups establish actual variables.
            if !output.status.success() {
                continue;
            }
            ensure!(
                output.stdout.len() <= 1024 * 1024,
                "Tmux launch environment value exceeds size limit"
            );
            let value =
                String::from_utf8(output.stdout).context("Non-UTF8 tmux launch environment")?;
            let value = value.strip_suffix('\n').unwrap_or(&value);
            if value == format!("-{name}") {
                environment.remove(name);
            } else {
                let value = value
                    .strip_prefix(name)
                    .and_then(|value| value.strip_prefix('='))
                    .context("Invalid tmux launch environment response")?;
                environment.insert(name.into(), value.into());
            }
        }
        // Missing or removed sessions must never fall back to global state.
        ensure!(
            self.command().args(&scope).output()?.status.success(),
            "Selected tmux launch environment disappeared"
        );
        Ok(())
    }

    pub fn panes(&self) -> Result<Vec<Pane>> {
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
        ]
        .map(|s| format!("#{{{s}}}"))
        .join("\x1f");
        let raw = self.call(&["list-panes", "-a", "-F", &format])?;
        raw.lines().map(parse_pane).collect()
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

    pub fn open_project(&self, entry: &crate::history::Entry) -> Result<String> {
        ensure!(
            !entry.project.is_empty()
                && !entry.project.chars().any(char::is_control)
                && !entry.project.contains([':', '.']),
            "The original project name is not a valid tmux session name"
        );
        let socket_and_pid = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
        let server = crate::history::server_identity(socket_and_pid.trim());
        ensure!(
            !server.is_empty() && crate::history::same_server(&server, &entry.server),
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

    pub fn restore(&self, entry: &crate::history::Entry) -> Result<String> {
        let mut entry = entry.clone();
        recover_metadata(&mut entry)?;
        let resume = resume_arguments(&entry)?;
        let policy = crate::harnesses::policy(&entry.provider)?;
        let profile = crate::session_profiles::restore(&entry)?;
        let profile_arguments = profile
            .as_ref()
            .map(|(_, profile)| profile.arguments())
            .transpose()?
            .unwrap_or_default();
        let profile_environment = profile
            .as_ref()
            .map(|(token, _)| format!("{}={token}", crate::session_profiles::MARKER));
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
                && crate::history::server_namespace(&server)
                    == crate::history::server_namespace(&entry.server),
            "This history belongs to a different tmux socket"
        );
        ensure!(
            socket_and_pid.is_some() || !entry.project.is_empty(),
            "Restoring without a tmux server requires the recorded project name"
        );
        let sessions = if socket_and_pid.is_some() {
            self.call(&["list-sessions", "-F", "#{session_id}\x1f#{session_name}"])?
        } else {
            String::new()
        };
        let original = restore_session(&entry, &server, &sessions);
        let environment = self.launch_environment(original)?;
        let executable = provider_executable(&entry.provider, Path::new(&entry.cwd), &environment)?;
        let project = original
            .and_then(|session| {
                sessions.lines().find_map(|line| {
                    let (id, name) = line.split_once('\x1f')?;
                    (id == session).then_some(name)
                })
            })
            .unwrap_or(&entry.project);
        let master = self.master_guard(project)?;
        if master.is_some() {
            self.ensure_master_absent(project)?;
        }
        let window = entry
            .tab
            .split_once(": ")
            .and_then(|(index, name)| Some((index.parse::<u32>().ok()?, name)));
        let mut destination = original
            .map(|session| format!("{session}:"))
            .unwrap_or_default();
        let panes = if original.is_some() && window.is_some() {
            self.panes()?
        } else {
            Vec::new()
        };
        let mut reuse = None;
        if let (Some(session), Some((index, _))) = (original, window) {
            let mut candidates = panes
                .iter()
                .filter(|pane| pane.session == session && pane.window_index == index);
            if candidates.clone().next().is_none() {
                destination.push_str(&index.to_string());
            } else {
                // Pane IDs only identify the original split during this server
                // lifetime. Otherwise a single-pane window is unambiguous.
                let recorded = (entry.server == server)
                    .then(|| candidates.clone().find(|pane| pane.id == entry.pane))
                    .flatten();
                reuse = recorded
                    .or_else(|| {
                        let first = candidates.next()?;
                        candidates.next().is_none().then_some(first)
                    })
                    .filter(|pane| pane.can_respawn());
                if let Some(pane) = reuse {
                    destination = format!("{}:{}.{}", pane.session, pane.window, pane.id);
                }
            }
        }
        // tmux expands formats in -c; escape literal # characters in the path.
        let cwd = entry.cwd.replace('#', "##");
        let executable = executable.to_string_lossy();
        let mut args = if reuse.is_some() {
            vec!["respawn-pane", "-k"]
        } else {
            vec![
                if original.is_some() {
                    "new-window"
                } else {
                    "new-session"
                },
                "-d",
                "-P",
                "-F",
                if socket_and_pid.is_some() {
                    "#{session_id}:#{window_id}.#{pane_id}"
                } else {
                    "#{session_id}:#{window_id}.#{pane_id}\x1f#{pid}"
                },
            ]
        };
        args.extend(["-c", &cwd]);
        if original.is_some() {
            args.extend(["-t", &destination]);
        } else if !entry.project.is_empty()
            && !sessions.lines().any(|line| {
                line.split_once('\x1f')
                    .is_some_and(|(_, name)| name == entry.project)
            })
        {
            ensure!(
                !entry.project.chars().any(char::is_control) && !entry.project.contains([':', '.']),
                "The original project name is not a valid tmux session name"
            );
            args.extend(["-s", &entry.project]);
        }
        if reuse.is_none()
            && let Some((_, name)) =
                window.filter(|(_, name)| !name.is_empty() && !name.chars().any(char::is_control))
        {
            args.extend(["-n", name]);
        }
        args.push("--");
        policy.append_command(&mut args, &executable, profile_environment.as_deref());
        if entry.provider == "omp" {
            args.extend(["--cwd", entry.cwd.as_str()]);
        }
        args.extend(profile_arguments.iter().map(String::as_str));
        args.extend(resume);
        if let Some(guard) = &master {
            self.ensure_master_absent(project)?;
            guard.claim(project)?;
        }
        let (target, condition) = if let Some(socket_and_pid) = &socket_and_pid {
            // if-shell parses tmux commands, not a shell; preserve every argv.
            let mut command = args
                .iter()
                .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
                .collect::<Vec<_>>()
                .join(" ");
            let pid = socket_and_pid
                .trim()
                .rsplit_once(',')
                .context("Missing tmux server PID")?
                .1;
            ensure!(pid.parse::<u32>().is_ok(), "Invalid tmux server PID");
            let mut condition = format!("#{{==:#{{pid}},{pid}}}");
            let mut guard = vec!["if-shell", "-F"];
            if let Some(pane) = reuse {
                // Resolve and check the exact pane in the same command queue.
                condition = format!(
                    "#{{&&:{condition},#{{&&:#{{==:#{{pane_pid}},{}}},#{{&&:#{{==:#{{pane_dead}},{}}},#{{&&:#{{==:#{{pane_current_command}},{}}},#{{==:#{{window_index}},{}}}}}}}}}}}",
                    pane.pid,
                    u8::from(pane.dead),
                    pane.command,
                    pane.window_index
                );
                guard.extend(["-t", &destination]);
                command.push_str(&format!(
                    " ; display-message -p -t {destination} '#{{session_id}}:#{{window_id}}.#{{pane_id}}'"
                ));
            }
            guard.extend([condition.as_str(), command.as_str()]);
            (self.call(&guard)?.trim().to_owned(), condition)
        } else {
            // Only this requested restore starts a server. Capture its PID with
            // the created target so optional placement cannot affect a replacement.
            let created = self.call(&args)?;
            let (target, pid) = created
                .trim()
                .split_once('\x1f')
                .context("Missing restored tmux server identity")?;
            ensure!(
                pid.parse::<u32>().is_ok_and(|pid| pid > 0),
                "Invalid restored tmux server PID"
            );
            (target.to_owned(), format!("#{{==:#{{pid}},{pid}}}"))
        };
        ensure!(
            target.split_once(':').is_some_and(|(session, rest)| {
                exact_id(session, '$')
                    && rest
                        .split_once('.')
                        .is_some_and(|(window, pane)| exact_id(window, '@') && exact_id(pane, '%'))
            }),
            "The tmux server changed or returned an invalid restored target"
        );
        if original.is_none()
            && let Some((index, _)) = window
        {
            let (session, rest) = target.split_once(':').unwrap();
            let window = rest.split_once('.').unwrap().0;
            let source = format!("{session}:{window}");
            let destination = format!("{session}:{index}");
            // Optional placement only: a concurrent new window must never be
            // replaced. Without -k tmux safely rejects an occupied destination.
            let command = format!("move-window -s {source} -t {destination}");
            let _ = self.call(&["if-shell", "-F", &condition, &command]);
        }
        if let Some(guard) = &master {
            guard.record(&self.master_receipt(&target)?)?;
        }
        Ok(target)
    }

    /// Start in a fresh window, never replacing or relocating existing panes.
    /// Multiple argv entries force direct exec rather than shell interpretation.
    pub(crate) fn schedule_launch(
        &self,
        provider: &str,
        cwd: &str,
        session: &str,
        arguments: &[&str],
        session_id: Option<&str>,
    ) -> Result<String> {
        let (server, sessions) = if self.server_running()? {
            let raw = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
            (
                crate::history::server_identity(raw.trim()),
                self.call(&["list-sessions", "-F", "#{session_id}\x1f#{session_name}"])?,
            )
        } else {
            (String::new(), String::new())
        };
        let destination = sessions
            .lines()
            .find_map(|line| {
                let (id, name) = line.split_once('\x1f')?;
                (name == session).then_some(LaunchDestination::Existing {
                    server: &server,
                    session_id: id,
                })
            })
            .unwrap_or(LaunchDestination::New { name: session });
        if let Some(id) = session_id
            && let Some((token, profile)) = crate::session_profiles::lookup(
                self.socket.to_str().context("Non-UTF8 tmux socket")?,
                provider,
                id,
                None,
            )?
        {
            let selected_session = match &destination {
                LaunchDestination::Existing { session_id, .. } => Some(*session_id),
                LaunchDestination::New { .. } => None,
            };
            let launch_environment = self.launch_environment(selected_session)?;
            let executable = provider_executable(provider, Path::new(cwd), &launch_environment)?;
            let policy = crate::harnesses::policy(provider)?;
            let environment = format!("{}={token}", crate::session_profiles::MARKER);
            let profile_arguments = profile.arguments()?;
            let mut command = Vec::with_capacity(
                6 + policy.environment.len()
                    + policy.arguments.len()
                    + profile_arguments.len()
                    + arguments.len(),
            );
            policy.append_command(
                &mut command,
                executable.to_str().context("Non-UTF8 provider path")?,
                Some(&environment),
            );
            if provider == "omp" {
                command.extend(["--cwd", cwd]);
            }
            command.extend(profile_arguments.iter().map(String::as_str));
            command.extend_from_slice(arguments);
            return Ok(self.launch_command(cwd, destination, &command)?.target);
        }
        self.launch_agent(provider, cwd, destination, arguments)
    }

    /// Launch by exact selected server/session, or explicitly create a new name.
    /// A stale existing selection never falls back to creating a session.
    pub(crate) fn launch_agent(
        &self,
        provider: &str,
        cwd: &str,
        destination: LaunchDestination<'_>,
        arguments: &[&str],
    ) -> Result<String> {
        let profile = crate::session_profiles::Profile {
            provider: provider.into(),
            name: None,
        };
        Ok(self
            .launch_profile_arguments(provider, cwd, destination, &profile, arguments)?
            .target)
    }

    pub(crate) fn launch_profile(
        &self,
        provider: &str,
        cwd: &str,
        destination: LaunchDestination<'_>,
        profile: &crate::session_profiles::Profile,
    ) -> Result<LaunchReceipt> {
        self.launch_profile_arguments(provider, cwd, destination, profile, &[])
    }

    fn launch_profile_arguments(
        &self,
        provider: &str,
        cwd: &str,
        destination: LaunchDestination<'_>,
        profile: &crate::session_profiles::Profile,
        extra_arguments: &[&str],
    ) -> Result<LaunchReceipt> {
        ensure!(
            provider == profile.provider,
            "Native profile provider does not match launch provider"
        );
        let session = match &destination {
            LaunchDestination::Existing { session_id, .. } => Some(*session_id),
            LaunchDestination::New { .. } => None,
        };
        let arguments = profile.arguments()?;
        let policy = crate::harnesses::policy(provider)?;
        let launch_environment = self.launch_environment(session)?;
        let executable = provider_executable(provider, Path::new(cwd), &launch_environment)?;
        profile.available(Path::new(cwd), &executable, policy, &launch_environment)?;
        // Persist before any launch side effect. A lost receipt must never erase
        // the launch contract; hooks and process discovery retain the marker.
        let token = crate::session_profiles::prepare(&self.socket, profile)?;
        let environment = format!("{}={token}", crate::session_profiles::MARKER);
        let mut command = Vec::with_capacity(
            6 + policy.environment.len()
                + policy.arguments.len()
                + arguments.len()
                + extra_arguments.len(),
        );
        policy.append_command(
            &mut command,
            executable.to_str().context("Non-UTF8 provider path")?,
            Some(&environment),
        );
        if provider == "omp" {
            command.extend(["--cwd", cwd]);
        }
        command.extend(arguments.iter().map(String::as_str));
        command.extend_from_slice(extra_arguments);
        let mut receipt = self.launch_command(cwd, destination, &command)?;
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
        let project = self.launch_project(&destination)?;
        let guard = self.master_guard(&project)?;
        if let Some(guard) = &guard {
            return self.launch_master_command(guard, &project, cwd, destination, command);
        }
        validate_launch(cwd, command)?;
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
                    !name.is_empty()
                        && !name.starts_with('-')
                        && !name.contains([':', '.'])
                        && !name.chars().any(char::is_control),
                    "Invalid new tmux session name"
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
                let sessions =
                    self.call(&["list-sessions", "-F", "#{session_id}\x1f#{session_name}"])?;
                sessions
                    .lines()
                    .find_map(|line| {
                        let (id, name) = line.split_once('\x1f')?;
                        (id == *session_id).then(|| name.to_owned())
                    })
                    .context("Selected tmux session disappeared; refresh session discovery")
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
        validate_launch(cwd, command)?;
        ensure!(
            self.launch_project(&destination)? == project,
            "Master launch destination changed"
        );
        self.ensure_master_absent(project)?;
        guard.claim(project)?;
        let receipt = self.launch_command_unchecked(cwd, destination, command)?;
        let master = self.master_receipt(&receipt.target)?;
        ensure!(
            master.server == receipt.server_key,
            "Master server changed after launch; do not replay"
        );
        guard.record(&master)?;
        Ok(receipt)
    }

    pub(crate) fn ensure_master_absent(&self, project: &str) -> Result<()> {
        if !self.server_running()? {
            return Ok(());
        }
        let mut panes = self.panes()?;
        crate::codex::Monitor::default().refresh(&mut panes);
        let processes = crate::codex::processes();
        ensure!(
            processes.contains_key(&std::process::id()),
            "Master process discovery unavailable; refusing launch"
        );
        ensure_master_panes_absent(project, panes.iter(), &processes)
    }

    pub(crate) fn master_receipt(&self, target: &str) -> Result<crate::master_start::Receipt> {
        let raw = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
        let server = crate::history::server_identity(raw.trim());
        let panes = self.panes()?;
        let pane = panes
            .iter()
            .find(|pane| {
                !pane.dead && format!("{}:{}.{}", pane.session, pane.window, pane.id) == target
            })
            .context("Master launch target disappeared; startup is uncertain")?;
        let pane_start = crate::codex::process_start(pane.pid);
        ensure!(
            !server.is_empty() && !pane_start.is_empty(),
            "Master pane process identity unavailable"
        );
        Ok(crate::master_start::Receipt {
            target: target.into(),
            server,
            pane_pid: pane.pid,
            pane_start,
        })
    }

    /// Observation may settle only the exact recorded launch after its provider
    /// has a ready conversation. Contention or errors keep the durable fence;
    /// discovery must never adopt a different process or replay a launch.
    pub(crate) fn observe_master_start(&self, server: &str, panes: &[Pane]) {
        let Ok(Some(project)) = crate::master_start::project(&self.socket) else {
            return;
        };
        let mut agents = panes
            .iter()
            .filter(|pane| !pane.dead && pane.session_name == project)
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
        let target = format!("{}:{}.{}", pane.session, pane.window, pane.id);
        if let Ok(receipt) = self.master_receipt(&target)
            && receipt.server == server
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
        let cwd = cwd.replace('#', "##");
        let (existing, selection, server_pid, expected_server) = match destination {
            LaunchDestination::Existing { server, session_id } => {
                ensure!(exact_id(session_id, '$'), "Invalid exact tmux session ID");
                let current = self.call(&["display-message", "-p", "#{socket_path},#{pid}"])?;
                ensure!(
                    crate::history::server_identity(current.trim()) == server,
                    "Selected tmux server changed; refresh session discovery"
                );
                let (_, pid, _, _) = crate::history::server_parts(server)
                    .context("Invalid selected tmux server identity")?;
                (true, format!("{session_id}:"), Some(pid), Some(server))
            }
            LaunchDestination::New { name } => {
                ensure!(
                    !name.is_empty()
                        && !name.starts_with('-')
                        && !name.contains([':', '.'])
                        && !name.chars().any(char::is_control),
                    "Invalid new tmux session name"
                );
                (false, name.to_owned(), None, None)
            }
        };
        let mut args = vec![
            if existing {
                "new-window"
            } else {
                "new-session"
            },
            "-d",
            "-P",
            "-F",
            "#{session_id}:#{window_id}.#{pane_id}\x1f#{socket_path},#{pid}",
            "-c",
            &cwd,
        ];
        args.extend([if existing { "-t" } else { "-s" }, selection.as_str()]);
        args.extend(["--", "/usr/bin/env", "--"]);
        args.extend_from_slice(command);
        let launched = if let Some(pid) = server_pid {
            let session_id = selection.trim_end_matches(':');
            let condition =
                format!("#{{&&:#{{==:#{{pid}},{pid}}},#{{==:#{{session_id}},{session_id}}}}}");
            // tmux command parsing, not a shell; preserve every argv byte.
            let command = args
                .iter()
                .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
                .collect::<Vec<_>>()
                .join(" ");
            self.call(&["if-shell", "-F", "-t", &selection, &condition, &command])
        } else {
            self.call(&args)
        };
        let launched =
            launched.context("Agent launch may have started; do not replay this occurrence")?;
        let (target, raw_server) = launched
            .trim()
            .split_once('\x1f')
            .context("Agent launch returned no server identity; do not replay")?;
        ensure!(
            target.split_once(':').is_some_and(|(session, rest)| {
                exact_id(session, '$')
                    && rest
                        .split_once('.')
                        .is_some_and(|(window, pane)| exact_id(window, '@') && exact_id(pane, '%'))
            }),
            "Agent launch returned no exact target; selection changed or startup is uncertain, do not replay"
        );
        let server_key = crate::history::server_identity(raw_server);
        ensure!(
            crate::history::server_parts(&server_key)
                .is_some_and(|(_, _, start, boot)| !start.is_empty() && boot.is_some()),
            "Agent launch server identity is unavailable; do not replay"
        );
        ensure!(
            expected_server.is_none_or(|server| server == server_key),
            "Agent launch returned a different server; do not replay"
        );
        Ok(LaunchReceipt {
            target: target.to_owned(),
            server_key,
            launch_token: None,
        })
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

/// A snapshot agent is authoritative even when tmux reports a shell. Without
/// an agent identity, only a verified empty shell is safe: a child or non-shell
/// root can be a provider still starting, or one whose identity was lost.
pub(crate) fn ensure_master_panes_absent<'a>(
    project: &str,
    panes: impl Iterator<Item = &'a Pane>,
    processes: &std::collections::HashMap<u32, (u32, String)>,
) -> Result<()> {
    for pane in panes.filter(|pane| pane.session_name == project && !pane.dead) {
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

fn restore_session<'a>(
    entry: &crate::history::Entry,
    server: &str,
    sessions: &'a str,
) -> Option<&'a str> {
    sessions
        .lines()
        .filter_map(|line| line.split_once('\x1f'))
        .find_map(|(id, name)| {
            (exact_id(id, '$')
                && if entry.server == server {
                    id == entry.tmux_session
                } else {
                    !entry.project.is_empty() && name == entry.project
                })
            .then_some(id)
        })
}

fn recover_metadata(entry: &mut crate::history::Entry) -> Result<()> {
    if !entry.cwd.is_empty() || !matches!(entry.provider.as_str(), "omp" | "codex") {
        return Ok(());
    }
    if !entry.session_file.is_empty() {
        if let Some((id, cwd)) = session_metadata(
            Path::new(&entry.session_file),
            &entry.provider,
            &entry.session_id,
        ) {
            entry.session_id = id;
            entry.cwd = cwd;
        }
        return Ok(());
    }
    let roots = session_roots(&entry.provider);
    if let Some((path, cwd)) = find_session_metadata(&roots, &entry.provider, &entry.session_id)? {
        entry.cwd = cwd;
        entry.session_file = path.to_string_lossy().into_owned();
    }
    Ok(())
}

pub(crate) fn session_roots(provider: &str) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut roots = Vec::new();
    if provider == "codex" {
        if let Some(root) = std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|home| home.join(".codex")))
        {
            roots.extend([root.join("sessions"), root.join("archived_sessions")]);
        }
    } else if provider == "omp" {
        if let Some(root) = std::env::var_os("PI_CODING_AGENT_DIR").map(PathBuf::from) {
            roots.push(root.join("sessions"));
        }
        if let Some(home) = &home {
            roots.push(home.join(".omp/agent/sessions"));
        }
        if let Some(root) = std::env::var_os("XDG_DATA_HOME") {
            roots.push(PathBuf::from(root).join("omp/sessions"));
        }
    }
    roots
}

pub(crate) fn resolve_session_file(
    provider: &str,
    id: &str,
    hint: Option<&Path>,
) -> Result<Option<PathBuf>> {
    ensure!(
        matches!(provider, "omp" | "codex"),
        "Unsupported transcript provider: {provider}"
    );
    ensure!(safe_session_id(id), "Unsafe session ID");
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

pub(crate) fn session_metadata_file(
    file: &mut File,
    provider: &str,
    id: &str,
) -> Option<(String, String)> {
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut reader = BufReader::new(file.take(2 * 1024 * 1024));
    let mut first = String::new();
    reader
        .read_line(&mut first)
        .ok()
        .filter(|length| *length > 0)?;
    if !first.ends_with('\n') {
        return None;
    }
    let mut header: serde_json::Value = serde_json::from_str(&first).ok()?;
    if provider == "omp" && header["type"] == "title" {
        let mut second = String::new();
        reader
            .read_line(&mut second)
            .ok()
            .filter(|length| *length > 0)?;
        if !second.ends_with('\n') {
            return None;
        }
        header = serde_json::from_str(&second).ok()?;
    }
    let metadata = match provider {
        "omp" if header["type"] == "session" => &header,
        "codex" if header["type"] == "session_meta" => &header["payload"],
        _ => return None,
    };
    let saved_id = metadata["id"].as_str()?;
    let cwd = metadata["cwd"].as_str()?;
    (safe_session_id(saved_id)
        && (id.is_empty() || saved_id == id)
        && Path::new(cwd).is_absolute()
        && !cwd.chars().any(char::is_control))
    .then(|| (saved_id.into(), cwd.into()))
}

pub(crate) fn find_session_metadata(
    roots: &[PathBuf],
    provider: &str,
    id: &str,
) -> Result<Option<(PathBuf, String)>> {
    let suffix = format!("{}{id}.jsonl", if provider == "omp" { "_" } else { "-" });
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
            if kind.is_dir() && depth < 3 {
                pending.push((file.path(), depth + 1));
            } else if kind.is_file()
                && file
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.ends_with(&suffix))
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

fn session_metadata(path: &Path, provider: &str, id: &str) -> Option<(String, String)> {
    // Only inspect the header, optionally preceded by omp's fixed title slot.
    // Never parse messages or use a filename/title as conversation identity.
    let mut file = File::open(path).ok()?;
    session_metadata_file(&mut file, provider, id)
}

pub(crate) fn safe_session_id(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte))
}

fn resume_arguments(entry: &crate::history::Entry) -> Result<Vec<&str>> {
    ensure!(entry.exited, "Only exited history can be restored");
    ensure!(entry.process_exited(), "This agent is still running");
    ensure!(
        matches!(
            entry.provider.as_str(),
            "codex" | "omp" | "claude" | "opencode"
        ),
        "Cannot restore unknown provider: {}",
        entry.provider
    );
    let id = &entry.session_id;
    if entry.provider != "omp" || entry.session_file.is_empty() {
        ensure!(
            safe_session_id(id),
            "This history has no safe session ID to resume"
        );
    }
    ensure!(
        !entry.cwd.is_empty()
            && Path::new(&entry.cwd).is_absolute()
            && !entry.cwd.chars().any(char::is_control)
            && Path::new(&entry.cwd).is_dir(),
        "The saved working directory is missing or unavailable: {}",
        entry.cwd
    );
    let args = match entry.provider.as_str() {
        "codex" => vec!["resume", id],
        "omp" if !entry.session_file.is_empty() => {
            ensure!(
                Path::new(&entry.session_file).is_absolute()
                    && !entry.session_file.chars().any(char::is_control)
                    && Path::new(&entry.session_file).is_file(),
                "The saved omp session file is missing or unavailable"
            );
            vec!["--resume", &entry.session_file]
        }
        "omp" | "claude" => vec!["--resume", id],
        "opencode" => vec!["--session", id],
        _ => unreachable!(),
    };
    Ok(args)
}

pub(crate) fn provider_executable(
    provider: &str,
    cwd: &Path,
    environment: &std::collections::BTreeMap<String, String>,
) -> Result<PathBuf> {
    let policy = crate::harnesses::policy(provider)?;
    let configured_path = policy
        .environment
        .iter()
        .find_map(|assignment| assignment.strip_prefix("PATH="));
    let path = configured_path.or_else(|| environment.get("PATH").map(String::as_str));
    if let Some(path) = path {
        for directory in std::env::split_paths(&path) {
            let candidate = cwd.join(directory).join(provider);
            if candidate.metadata().is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            }) {
                return Ok(candidate);
            }
        }
    }
    bail!("The {provider} executable is not available in PATH")
}

fn parse_pane(line: &str) -> Result<Pane> {
    let p: Vec<_> = line.split('\x1f').collect();
    if p.len() != 16 {
        bail!("Invalid tmux pane record");
    }
    Ok(Pane {
        session: p[0].into(),
        session_name: p[1].into(),
        attached: p[2] != "0",
        activity: p[3].parse()?,
        window: p[4].into(),
        window_index: p[5].parse()?,
        window_name: p[6].into(),
        window_active: p[7] == "1",
        id: p[8].into(),
        index: p[9].parse()?,
        active: p[10] == "1",
        pid: p[11].parse()?,
        command: p[12].into(),
        cwd: p[13].into(),
        dead: p[14] == "1",
        title: p[15].into(),
        agents: vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn master_launch_and_old_restore_reject_live_nested_replacement() {
        let mut pane = master_pane();
        pane.agents.push(Agent {
            provider: "omp".into(),
            title: "Master".into(),
            pid: 102,
            session_id: "replacement-conversation".into(),
            state: crate::codex::State::Input,
            question_pending: false,
            detail: String::new(),
            updated_ms: 0,
            source: "hook".into(),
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

    fn exited_entry(cwd: &Path) -> crate::history::Entry {
        crate::history::Entry {
            server: "fixture".into(),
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
    fn restored_project_uses_names_only_across_lifetimes() {
        let dir = tempfile::tempdir().unwrap();
        let mut entry = exited_entry(dir.path());
        entry.server = "/tmp/socket,123,99,old-boot".into();
        entry.project = "project [literal]".into();
        let sessions = "$1\x1funrelated\n$7\x1fproject [literal]\n$9\x1fproject\n";
        assert_eq!(restore_session(&entry, &entry.server, sessions), Some("$1"));
        assert_eq!(
            restore_session(&entry, "/tmp/socket,456,12,new-boot", sessions),
            Some("$7")
        );
        let recreated = "$7\x1fproject [literal]\n";
        assert_eq!(restore_session(&entry, &entry.server, recreated), None);
        entry.project = "missing".into();
        assert_eq!(
            restore_session(&entry, "/tmp/socket,456,12,new-boot", sessions),
            None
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
        assert!(session_metadata(&session, "omp", "different-thread").is_none());
        assert!(session_metadata(&session, "codex", "thread-123").is_none());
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
        assert!(session_metadata(&path, "omp", "exact").is_none());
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
            session_metadata_file(&mut opened, "omp", "exact"),
            Some(("exact".into(), dir.path().to_string_lossy().into_owned()))
        );
        assert!(session_metadata(&path, "omp", "exact").is_none());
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
            find_session_metadata(&roots, "codex", "thread-123")
                .unwrap()
                .is_none()
        );
        let exact = serde_json::json!({"type": "session_meta", "payload": {"id": "thread-123", "cwd": dir.path(), "instructions": "x".repeat(96 * 1024)}});
        fs::write(&candidate, format!("{exact}\nnot a JSON message\n")).unwrap();
        assert_eq!(
            find_session_metadata(&roots, "codex", "thread-123").unwrap(),
            Some((candidate.clone(), dir.path().to_string_lossy().into_owned()))
        );
        fs::write(
            root.join("rollout-copy-thread-123.jsonl"),
            format!("{exact}\n"),
        )
        .unwrap();
        assert!(find_session_metadata(&roots, "codex", "thread-123").is_err());
    }
}
