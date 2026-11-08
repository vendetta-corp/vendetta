//! How the core launches and restores agents in a host: provider commands
//! and profiles, the durable launch journal that lets an exited conversation
//! resume exactly, and the Master's single-launch fence. The host only places
//! a command in a pane and reports which process started there.
use crate::host::{Host, LaunchDestination, LaunchReceipt, Pane};
use crate::providers::{resume_arguments, safe_session_id, session_metadata};
use anyhow::{Context, Result, ensure};
use muxscope_protocol::Provider;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Deserialize, Serialize)]
struct SavedLaunch {
    provider: String,
    cwd: String,
    command: Vec<String>,
    #[serde(default)]
    session: Option<String>,
    /// The conversation this launch resumed, which names the process until
    /// its provider reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resumed: Option<String>,
    /// The conversation of the agent that launched it, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launched_by: Option<String>,
    /// The schedule that started it, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scheduled_by: Option<String>,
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
            && meta.uid() == muxscope_protocol::process::uid()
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
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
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
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == muxscope_protocol::process::uid()
            && meta.mode() & 0o077 == 0
            && meta.len() <= 1024 * 1024,
        "Invalid private launch snapshot"
    );
    Ok(Some(serde_json::from_reader(file)?))
}

fn process_launch_path(server: &str, pid: u32, start: &str) -> Result<PathBuf> {
    Ok(resume_store()?.join(process_launch_name(server, pid, start)))
}

fn process_launch_name(server: &str, pid: u32, start: &str) -> String {
    format!(
        "process-{}.json",
        launch_key(&[server, &pid.to_string(), start])
    )
}

/// The conversation Muxscope resumed in this exact pane root process, as
/// its launch recorded it. Reads only: no journal means none.
pub(crate) fn resumed_session(
    server: &str,
    provider: Provider,
    pid: u32,
    start: &str,
) -> Option<String> {
    resumed_session_in(
        &crate::hooks::directory().join("conversation-launches"),
        server,
        provider,
        pid,
        start,
    )
}

fn resumed_session_in(
    dir: &Path,
    server: &str,
    provider: Provider,
    pid: u32,
    start: &str,
) -> Option<String> {
    read_private_json::<SavedLaunch>(&dir.join(process_launch_name(server, pid, start)))
        .ok()
        .flatten()
        .filter(|saved| saved.provider == provider.as_str())?
        .resumed
        .filter(|id| safe_session_id(id))
}

/// What launched a process through Muxscope: another agent's conversation,
/// or a schedule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Origin {
    pub agent: Option<String>,
    pub schedule: Option<String>,
}

impl Origin {
    pub(crate) fn is_known(&self) -> bool {
        self.agent.is_some() || self.schedule.is_some()
    }
}

/// What launched this exact pane root process through Muxscope, as its
/// launch recorded it; also once it has ended.
pub(crate) fn origin(server: &str, pid: u32, start: &str) -> Origin {
    origin_in(
        &crate::hooks::directory().join("conversation-launches"),
        server,
        pid,
        start,
    )
}

fn origin_in(dir: &Path, server: &str, pid: u32, start: &str) -> Origin {
    read_private_json::<SavedLaunch>(&dir.join(process_launch_name(server, pid, start)))
        .ok()
        .flatten()
        .map(|saved| Origin {
            agent: saved.launched_by,
            schedule: saved.scheduled_by,
        })
        .unwrap_or_default()
}

/// Records what launched what `receipt` started.
pub(crate) fn record_origin<H: Host + ?Sized>(
    host: &H,
    receipt: &LaunchReceipt,
    origin: &Origin,
) -> Result<()> {
    let root = host.master_receipt(&receipt.location())?;
    let path = process_launch_path(&root.server, root.pane_pid, &root.pane_start)?;
    let mut saved =
        read_private_json::<SavedLaunch>(&path)?.context("missing durable launch arguments")?;
    saved.launched_by.clone_from(&origin.agent);
    saved.scheduled_by.clone_from(&origin.schedule);
    save_launch_value(&path, &saved)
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
    session: String,
}

#[derive(Deserialize, Serialize)]
struct ResumeIntent {
    receipt: Option<crate::master_start::Receipt>,
}

impl ResumeGuard {
    fn acquire<H: Host + ?Sized>(host: &H, provider: &str, session: &str) -> Result<Self> {
        ensure!(safe_session_id(session), "Missing safe resume conversation");
        // A conversation runs once, wherever it is shown.
        let mut guard = Self::at(&resume_store()?, &launch_key(&[provider, session]))?;
        guard.session = session.into();
        let mut panes = host.panes()?;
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
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(dir.join(format!("{key}.lock")))?;
        let meta = lock.metadata()?;
        ensure!(
            meta.is_file()
                && meta.uid() == muxscope_protocol::process::uid()
                && meta.mode() & 0o077 == 0,
            "Invalid private resume lock"
        );
        lock.try_lock()
            .context("Conversation resume is already in progress")?;
        let guard = Self {
            _lock: lock,
            path: dir.join(format!("{key}.json")),
            session: String::new(),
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

    fn record<H: Host + ?Sized>(&self, host: &H, receipt: &LaunchReceipt) -> Result<()> {
        let receipt = host.master_receipt(&receipt.location())?;
        save_launch_value(
            &self.path,
            &ResumeIntent {
                receipt: Some(receipt),
            },
        )
    }
}

fn remember_launch<H: Host + ?Sized>(
    host: &H,
    provider: &str,
    cwd: &str,
    destination: LaunchDestination<'_>,
    command: &[&str],
    base_len: usize,
    resume: Option<&ResumeGuard>,
) -> Result<LaunchReceipt> {
    let receipt = command_with_resume(host, cwd, destination, command, resume)?;
    let root = host.master_receipt(&receipt.location())?;
    let saved = SavedLaunch {
        provider: provider.into(),
        cwd: cwd.into(),
        command: command[..base_len]
            .iter()
            .map(|value| (*value).into())
            .collect(),
        session: None,
        resumed: resume.map(|guard| guard.session.clone()),
        launched_by: None,
        scheduled_by: None,
    };
    save_launch_value(
        &process_launch_path(&root.server, root.pane_pid, &root.pane_start)?,
        &saved,
    )?;
    Ok(receipt)
}

pub(crate) fn validate_idle_restore(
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

pub(crate) fn restore<H: Host + ?Sized>(
    host: &H,
    entry: &crate::history::Entry,
) -> Result<LaunchReceipt> {
    let mut entry = entry.clone();
    crate::providers::recover_metadata(&mut entry)?;
    let server = host.server_key()?;
    ensure!(
        !server.is_empty()
            && (entry.server.is_empty()
                || crate::history::server_namespace(&server)
                    == crate::history::server_namespace(&entry.server)),
        "This history belongs to a different tmux socket"
    );
    let guard = ResumeGuard::acquire(host, &entry.provider, &entry.session_id)?;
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
        let receipt = remember_launch(
            host,
            &entry.provider,
            &saved.cwd,
            LaunchDestination::New {
                name: &entry.project,
            },
            &command,
            base_len,
            Some(&guard),
        )?;
        guard.record(host, &receipt)?;
        // The canvas's line to what launched it is not worth failing a restore.
        let origin = Origin {
            agent: saved.launched_by.clone(),
            schedule: saved.scheduled_by.clone(),
        };
        if origin.is_known() {
            let _ = record_origin(host, &receipt, &origin);
        }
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
    let executable = crate::providers::provider_executable(provider, Path::new(&entry.cwd))?;
    let mut command = Vec::new();
    policy.append_command(
        &mut command,
        executable.to_str().context("Non-UTF8 provider path")?,
        profile_environment.as_deref(),
    );
    command.extend(profile_arguments.iter().map(String::as_str));
    let base_len = command.len();
    command.extend(resume);
    let receipt = remember_launch(
        host,
        &entry.provider,
        &entry.cwd,
        LaunchDestination::New {
            name: &entry.project,
        },
        &command,
        base_len,
        Some(&guard),
    )?;
    guard.record(host, &receipt)?;
    Ok(receipt)
}

/// Start a native agent pane without changing the selected window or pane.
/// The configured session names the real project session.
pub(crate) fn scheduled<H: Host + ?Sized>(
    host: &H,
    provider: Provider,
    cwd: &str,
    session: &str,
    arguments: &[&str],
    session_id: Option<&str>,
) -> Result<LaunchReceipt> {
    let guard = session_id
        .map(|id| ResumeGuard::acquire(host, provider.as_str(), id))
        .transpose()?;
    let destination = LaunchDestination::New { name: session };
    if let Some(id) = session_id
        && let Some(saved) =
            read_private_json::<SavedLaunch>(&conversation_launch_path(provider.as_str(), id)?)?
    {
        ensure!(
            provider == saved.provider && saved.session.as_deref() == Some(id) && saved.cwd == cwd,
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
        let receipt = remember_launch(
            host,
            provider.as_str(),
            cwd,
            destination,
            &command,
            base_len,
            Some(guard),
        )?;
        guard.record(host, &receipt)?;
        return Ok(receipt);
    }
    let profile = session_id
        .map(|id| crate::session_profiles::lookup(provider.as_str(), id, None))
        .transpose()?
        .flatten();
    let executable = crate::providers::provider_executable(provider, Path::new(cwd))?;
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
    let receipt = remember_launch(
        host,
        provider.as_str(),
        cwd,
        destination,
        &command,
        base_len,
        guard.as_ref(),
    )?;
    if let Some(guard) = &guard {
        guard.record(host, &receipt)?;
    }
    Ok(receipt)
}

/// Resume a project file's declared agent: its exact conversation, in its
/// project's Agents window, with the model and effort its file names now.
pub(crate) fn declared<H: Host + ?Sized>(
    host: &H,
    provider: Provider,
    cwd: &str,
    project: &str,
    choice: &crate::harnesses::Choice,
    session_id: &str,
) -> Result<LaunchReceipt> {
    let guard = ResumeGuard::acquire(host, provider.as_str(), session_id)?;
    let file = crate::providers::resolve_session_file(provider, session_id, None)?
        .context("Its conversation's transcript is gone")?;
    let file = file.to_str().context("Non-UTF8 session file")?;
    let resume = match provider {
        Provider::Omp | Provider::Claude => ["--resume", file],
        Provider::Codex => ["resume", session_id],
        _ => anyhow::bail!("{provider} cannot be resumed"),
    };
    let policy = crate::harnesses::policy(provider)?;
    let chosen = crate::harnesses::arguments(provider, choice)?;
    let executable = crate::providers::provider_executable(provider, Path::new(cwd))?;
    let mut command = Vec::new();
    policy.append_command(
        &mut command,
        executable.to_str().context("Non-UTF8 provider path")?,
        None,
    );
    command.extend(chosen.iter().map(String::as_str));
    let base_len = command.len();
    command.extend(resume);
    validate_launch(cwd, &command)?;
    // From here the host was asked to launch: an error is no proof nothing ran.
    let uncertain = |error| crate::schedule_dispatch::uncertain(error, serde_json::Value::Null);
    let receipt = remember_launch(
        host,
        provider.as_str(),
        cwd,
        LaunchDestination::New { name: project },
        &command,
        base_len,
        Some(&guard),
    )
    .map_err(uncertain)?;
    guard.record(host, &receipt).map_err(uncertain)?;
    Ok(receipt)
}

/// Resolve an exact selected session to its real project name, or use a name
/// directly. A stale exact selection never falls back to another project.
/// `choice`'s model and effort are part of the launch a restore repeats;
/// `arguments` are this launch's alone.
pub(crate) fn agent<H: Host + ?Sized>(
    host: &H,
    provider: Provider,
    cwd: &str,
    destination: LaunchDestination<'_>,
    choice: &crate::harnesses::Choice,
    arguments: &[&str],
) -> Result<LaunchReceipt> {
    let policy = crate::harnesses::policy(provider)?;
    let chosen = crate::harnesses::arguments(provider, choice)?;
    let executable = crate::providers::provider_executable(provider, Path::new(cwd))?;
    let mut command = Vec::with_capacity(
        3 + policy.environment.len() + policy.arguments.len() + chosen.len() + arguments.len(),
    );
    policy.append_command(
        &mut command,
        executable.to_str().context("Non-UTF8 provider path")?,
        None,
    );
    command.extend(chosen.iter().map(String::as_str));
    let base_len = command.len();
    command.extend_from_slice(arguments);
    remember_launch(
        host,
        provider.as_str(),
        cwd,
        destination,
        &command,
        base_len,
        None,
    )
}

pub(crate) fn profile<H: Host + ?Sized>(
    host: &H,
    provider: Provider,
    cwd: &str,
    destination: LaunchDestination<'_>,
    profile: &crate::session_profiles::Profile,
    choice: &crate::harnesses::Choice,
    extra: &[&str],
) -> Result<LaunchReceipt> {
    ensure!(
        provider.as_str() == profile.provider.as_str(),
        "Session capability profile provider does not match launch provider"
    );
    ensure!(
        profile.model.is_none() || choice.model.is_none(),
        "The session profile names the model already"
    );
    let chosen = crate::harnesses::arguments(provider, choice)?;
    let arguments = crate::session_profiles::arguments(profile)?;
    let policy = crate::harnesses::policy(provider)?;
    let executable = crate::providers::provider_executable(provider, Path::new(cwd))?;
    // Persist before any launch side effect. A lost receipt must never erase
    // the launch contract; the inherited marker is recorded by lifecycle discovery.
    let token = crate::session_profiles::prepare(profile)?;
    let environment = format!("{}={token}", crate::session_profiles::MARKER);
    let mut command = Vec::with_capacity(
        4 + policy.environment.len()
            + policy.arguments.len()
            + chosen.len()
            + arguments.len()
            + extra.len(),
    );
    policy.append_command(
        &mut command,
        executable.to_str().context("Non-UTF8 provider path")?,
        Some(&environment),
    );
    // The profile's arguments end the restored command, which checks them.
    command.extend(chosen.iter().map(String::as_str));
    command.extend(arguments.iter().map(String::as_str));
    let base_len = command.len();
    command.extend_from_slice(extra);
    let mut receipt = remember_launch(
        host,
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
pub(crate) fn command<H: Host + ?Sized>(
    host: &H,
    cwd: &str,
    destination: LaunchDestination<'_>,
    command: &[&str],
) -> Result<LaunchReceipt> {
    command_with_resume(host, cwd, destination, command, None)
}

fn command_with_resume<H: Host + ?Sized>(
    host: &H,
    cwd: &str,
    destination: LaunchDestination<'_>,
    command: &[&str],
    resume: Option<&ResumeGuard>,
) -> Result<LaunchReceipt> {
    let project = host.launch_project(&destination)?;
    let guard = master_guard(host, &project)?;
    if let Some(guard) = &guard {
        return master_command_with_resume(
            host,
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
    place(host, cwd, destination, command)
}

fn master_guard<H: Host + ?Sized>(
    host: &H,
    project: &str,
) -> Result<Option<crate::master_start::Guard>> {
    if crate::master_start::project(host.socket())? == Some(project) {
        Ok(Some(crate::master_start::Guard::acquire(
            host.socket(),
            project,
        )?))
    } else {
        Ok(None)
    }
}

/// Caller already holds the shared durable lock (automatic startup uses
/// this entry point to avoid acquiring the same lock twice).
pub(crate) fn master_command<H: Host + ?Sized>(
    host: &H,
    guard: &crate::master_start::Guard,
    project: &str,
    cwd: &str,
    destination: LaunchDestination<'_>,
    command: &[&str],
) -> Result<LaunchReceipt> {
    master_command_with_resume(host, guard, project, cwd, destination, command, None)
}

fn master_command_with_resume<H: Host + ?Sized>(
    host: &H,
    guard: &crate::master_start::Guard,
    project: &str,
    cwd: &str,
    destination: LaunchDestination<'_>,
    command: &[&str],
    resume: Option<&ResumeGuard>,
) -> Result<LaunchReceipt> {
    validate_launch(cwd, command)?;
    ensure!(
        host.launch_project(&destination)? == project,
        "Master launch destination changed"
    );
    ensure_master_absent(host, project)?;
    guard.claim(project)?;
    if let Some(resume) = resume {
        resume.claim()?;
    }
    let receipt = place(host, cwd, destination, command)?;
    let master = host.master_receipt(&receipt.location())?;
    ensure!(
        master.server == receipt.server_key,
        "Master server changed after launch; do not replay"
    );
    guard.record(&master)?;
    Ok(receipt)
}

pub(crate) fn ensure_master_absent<H: Host + ?Sized>(host: &H, project: &str) -> Result<()> {
    let mut panes = host.panes()?;
    crate::codex::Monitor::default().refresh(&mut panes);
    let processes = crate::codex::processes();
    ensure!(
        processes.contains_key(&std::process::id()),
        "Master process discovery unavailable; refusing launch"
    );
    ensure_master_panes_absent(project, panes.iter(), &processes)
}

/// Observation may settle only the exact recorded launch after its provider
/// has a ready conversation. Contention or errors keep the durable fence;
/// discovery must never adopt a different process or replay a launch.
pub(crate) fn observe_master_start<H: Host + ?Sized>(host: &H, _server: &str, panes: &[Pane]) {
    let Ok(Some(project)) = crate::master_start::project(host.socket()) else {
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
    let Ok(guard) = crate::master_start::Guard::acquire(host.socket(), project) else {
        return;
    };
    if !guard.pending().unwrap_or(true) {
        return;
    }
    if let Ok(receipt) = host.master_receipt(&pane.location())
        && receipt.server == pane.server
        && receipt.pane_pid == pane.pid
    {
        let _ = guard.confirm(&receipt);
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
            crate::host::is_shell(command)
                && !processes.values().any(|(parent, _)| *parent == pane.pid),
            "Master project {project} has a live or unidentified process in {}; inspect the current Master before launching or restoring another conversation",
            pane.id
        );
    }
    Ok(())
}

/// Place a checked launch. Muxscope launches are explicit, so a new project
/// does not stop at Claude's workspace trust dialog.
fn place<H: Host + ?Sized>(
    host: &H,
    cwd: &str,
    destination: LaunchDestination<'_>,
    command: &[&str],
) -> Result<LaunchReceipt> {
    if crate::providers::claude::launches(command) {
        let _ = crate::providers::claude::trust_workspace(Path::new(cwd));
    }
    host.place(cwd, destination, command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::Agent;
    use crate::host::tests::master_pane;
    use crate::providers::sessions::tests::{CLAUDE_ID, claude_record, exited_entry};

    #[test]
    fn claude_restore_requires_matching_persisted_metadata() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join(format!("{CLAUDE_ID}.jsonl"));
        fs::write(&path, format!("{}\n", claude_record(dir.path()))).unwrap();
        let mut entry = exited_entry(dir.path());
        entry.provider = "claude".into();
        entry.session_id = CLAUDE_ID.into();
        entry.session_file = path.to_string_lossy().into_owned();
        entry.cwd.clear();
        crate::providers::recover_metadata(&mut entry).unwrap();
        assert_eq!(entry.cwd, dir.path().to_string_lossy());
        let saved = SavedLaunch {
            provider: entry.provider.clone(),
            cwd: entry.cwd.clone(),
            session: Some(entry.session_id.clone()),
            resumed: None,
            launched_by: None,
            scheduled_by: None,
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
        assert!(crate::providers::recover_metadata(&mut entry).is_err());
        assert_eq!(entry.cwd, "/");
        assert!(restored.validate(&entry).is_err());
        assert!(resume_arguments(&entry).is_err());
        entry = original;
        fs::write(&path, "{\"type\":\"queue-operation\"}\n").unwrap();
        assert!(resume_arguments(&entry).is_err());
        assert!(crate::providers::recover_metadata(&mut entry).is_err());
    }

    /// A lock just released can stay held for a moment by a child another
    /// test forked meanwhile, until that child execs.
    fn reacquire(dir: &Path, key: &str) -> ResumeGuard {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match ResumeGuard::at(dir, key) {
                Ok(guard) => return guard,
                Err(error)
                    if format!("{error:#}").contains("already in progress")
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(error) => panic!("{error:#}"),
            }
        }
    }

    #[test]
    fn resume_fence_serializes_launches_and_retains_unknown_outcomes() {
        let dir = crate::test_support::tempdir().unwrap();
        let boot = muxscope_protocol::process::boot_id();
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
        let recovered = reacquire(dir.path(), "thread");
        recovered.claim().unwrap();
        drop(recovered);
        assert!(ResumeGuard::at(dir.path(), "thread").is_err());
    }

    #[test]
    fn rejected_launch_does_not_consume_resume() {
        let dir = crate::test_support::tempdir().unwrap();
        let guard = ResumeGuard::at(dir.path(), "thread").unwrap();
        let hosts = crate::host::Hosts::new(dir.path().join("unused.sock"));
        let error = command_with_resume(
            &hosts,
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
        // A child another test spawns holds a copy of the lock until it execs.
        let reacquired = (0..200).any(|_| {
            ResumeGuard::at(dir.path(), "thread").is_ok() || {
                std::thread::sleep(std::time::Duration::from_millis(10));
                false
            }
        });
        assert!(reacquired);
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
            resumed: None,
            launched_by: None,
            scheduled_by: None,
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
    fn a_resume_launch_names_its_conversation_for_that_process_alone() {
        let dir = crate::test_support::tempdir().unwrap();
        let saved = |provider: &str, resumed: Option<&str>| SavedLaunch {
            provider: provider.into(),
            cwd: "/tmp".into(),
            session: None,
            resumed: resumed.map(String::from),
            launched_by: None,
            scheduled_by: None,
            command: vec!["/bin/claude".into()],
        };
        let path = dir.path().join(process_launch_name("server", 7, "70"));
        save_launch_value(&path, &saved("claude", Some("abc-1"))).unwrap();
        let found =
            |provider, pid, start| resumed_session_in(dir.path(), "server", provider, pid, start);
        assert_eq!(found(Provider::Claude, 7, "70").as_deref(), Some("abc-1"));
        assert_eq!(found(Provider::Codex, 7, "70"), None);
        assert_eq!(found(Provider::Claude, 7, "71"), None);
        assert_eq!(found(Provider::Claude, 8, "70"), None);
        save_launch_value(&path, &saved("claude", None)).unwrap();
        assert_eq!(found(Provider::Claude, 7, "70"), None);
        save_launch_value(&path, &saved("claude", Some("../escape"))).unwrap();
        assert_eq!(found(Provider::Claude, 7, "70"), None);
    }

    #[test]
    fn a_launch_remembers_the_conversation_or_schedule_that_launched_it() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join(process_launch_name("server", 7, "70"));
        let mut saved = SavedLaunch {
            provider: "claude".into(),
            cwd: "/tmp".into(),
            session: None,
            resumed: None,
            launched_by: None,
            scheduled_by: None,
            command: vec!["/bin/claude".into()],
        };
        save_launch_value(&path, &saved).unwrap();
        assert!(!origin_in(dir.path(), "server", 7, "70").is_known());
        saved.launched_by = Some("conv-master".into());
        save_launch_value(&path, &saved).unwrap();
        let found = |pid, start| origin_in(dir.path(), "server", pid, start);
        assert_eq!(found(7, "70").agent.as_deref(), Some("conv-master"));
        assert_eq!(found(7, "71"), Origin::default());
        assert_eq!(origin_in(dir.path(), "other", 7, "70"), Origin::default());
        saved.launched_by = None;
        saved.scheduled_by = Some("daily-seo".into());
        save_launch_value(&path, &saved).unwrap();
        assert_eq!(
            found(7, "70"),
            Origin {
                agent: None,
                schedule: Some("daily-seo".into())
            }
        );
    }

    #[test]
    fn saved_launch_rejects_corruption_symlinks_and_conversation_changes() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join("launch.json");
        let mut entry = exited_entry(dir.path());
        let saved = SavedLaunch {
            provider: entry.provider.clone(),
            cwd: entry.cwd.clone(),
            session: Some(entry.session_id.clone()),
            resumed: None,
            launched_by: None,
            scheduled_by: None,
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
}
