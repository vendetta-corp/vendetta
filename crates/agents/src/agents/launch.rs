//! How the core launches and restores agents in a host: provider commands
//! and profiles, the durable launch journal that lets an exited conversation
//! resume exactly, and the Master's single-launch fence. The host only places
//! a command in a pane and reports which process started there.
use crate::agents::harness::{resume_arguments, safe_session_id};
use crate::terminals::terminal::{LaunchDestination, LaunchReceipt, Pane, Terminal};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Read,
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
    /// Where it took each login, which a resume takes again (#370).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    logins: Vec<vendetta_protocol::rpc::ui::AgentLogin>,
    /// The login it started on, which a resume starts on again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    login: Option<vendetta_protocol::rpc::ui::AgentLogin>,
}

impl SavedLaunch {
    fn validate(&self, entry: &crate::agents::history::Entry) -> Result<()> {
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
        profile: Option<(String, crate::agents::session_profiles::Profile)>,
    ) -> Result<()> {
        let marker = format!("{}=", crate::agents::session_profiles::MARKER);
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
                            .ends_with(&crate::agents::session_profiles::arguments(&profile)?),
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
    let dir = crate::agents::hooks::directory().join("conversation-launches");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let meta = fs::symlink_metadata(&dir)?;
    ensure!(
        meta.is_dir()
            && meta.uid() == vendetta_protocol_rt::process::uid()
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
            && meta.uid() == vendetta_protocol_rt::process::uid()
            && meta.mode() & 0o077 == 0
            && meta.len() <= 1024 * 1024,
        "Invalid private launch snapshot"
    );
    // Read whole: `from_reader` on a bare file reads a byte per call.
    let mut raw = Vec::with_capacity(meta.len() as usize);
    file.take(1024 * 1024 + 1).read_to_end(&mut raw)?;
    Ok(Some(serde_json::from_slice(&raw)?))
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

/// The conversation Vendetta resumed in this exact pane root process, as
/// its launch recorded it. Reads only: no journal means none.
pub(super) fn resumed_session(
    server: &str,
    provider: &str,
    pid: u32,
    start: &str,
) -> Option<String> {
    resumed_session_in(
        &crate::agents::hooks::directory().join("conversation-launches"),
        server,
        provider,
        pid,
        start,
    )
}

fn resumed_session_in(
    dir: &Path,
    server: &str,
    provider: &str,
    pid: u32,
    start: &str,
) -> Option<String> {
    type Stamp = (u64, i64, i64);
    type Cached = std::collections::HashMap<String, Option<(String, Option<String>)>>;
    type Cache = Option<(PathBuf, Stamp, Cached)>;
    vendetta_instance::instance_local! {
        static RESUMED: std::sync::Mutex<Cache> = std::sync::Mutex::new(None);
    }
    let dir_stamp = std::fs::metadata(dir).ok().map(|meta| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            (meta.ino(), meta.mtime(), meta.mtime_nsec())
        }
        #[cfg(not(unix))]
        {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .unwrap_or_default();
            (0, mtime.as_secs() as i64, mtime.subsec_nanos() as i64)
        }
    });
    let name = process_launch_name(server, pid, start);
    if let Some(stamp) = dir_stamp {
        let mut cache = RESUMED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((cached_dir, cached_stamp, map)) = cache.as_mut()
            && *cached_dir == dir
            && *cached_stamp == stamp
        {
            if let Some(entry) = map.get(&name) {
                return entry
                    .as_ref()
                    .filter(|(p, _)| p == provider)
                    .and_then(|(_, id)| id.clone());
            }
        } else {
            *cache = Some((dir.to_path_buf(), stamp, std::collections::HashMap::new()));
        }
    }
    let saved = read_private_json::<SavedLaunch>(&dir.join(&name))
        .ok()
        .flatten()
        .map(|saved| {
            (
                saved.provider,
                saved.resumed.filter(|id| safe_session_id(id)),
            )
        });
    if let Some(stamp) = dir_stamp {
        let mut cache = RESUMED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((cached_dir, cached_stamp, map)) = cache.as_mut()
            && *cached_dir == dir
            && *cached_stamp == stamp
        {
            if map.len() >= 512 && !map.contains_key(&name) {
                map.clear();
            }
            map.insert(name, saved.clone());
        }
    }
    saved.filter(|(p, _)| p == provider).and_then(|(_, id)| id)
}

/// What launched a process through Vendetta: another agent's conversation,
/// or a schedule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Origin {
    pub agent: Option<String>,
    pub schedule: Option<String>,
}

impl Origin {
    pub(super) fn is_known(&self) -> bool {
        self.agent.is_some() || self.schedule.is_some()
    }
}

/// What launched this exact pane root process through Vendetta, as its
/// launch recorded it; also once it has ended.
pub fn origin(server: &str, pid: u32, start: &str) -> Origin {
    origin_in(
        &crate::agents::hooks::directory().join("conversation-launches"),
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

/// A running agent moved to `choice`'s model, effort, or both: the launch a
/// restore repeats, of its pane root process and of its conversation, runs
/// with them from now on. Whether a saved launch took them; none is kept
/// for an agent Vendetta did not launch, and one under a session profile
/// keeps the profile's.
pub fn rechoose(
    server: &str,
    pane_pid: u32,
    pane_start: &str,
    provider: &str,
    session: &str,
    choice: &crate::agents::harnesses::Choice,
) -> Result<bool> {
    let chosen = crate::agents::harnesses::arguments(provider, choice)?;
    let mut changed = false;
    for (path, saved) in saved_launches(server, pane_pid, pane_start, provider, session)? {
        changed |= rewrite(&path, saved, &flag_names(&chosen), &chosen)?;
    }
    Ok(changed)
}

/// The arguments by which the agent's saved launch names its model, as
/// `model`'s would; none when it names none. `None` with no launch that
/// [`rechoose`] changes.
pub fn model_arguments(
    server: &str,
    pane_pid: u32,
    pane_start: &str,
    provider: &str,
    session: &str,
    model: &str,
) -> Result<Option<Vec<String>>> {
    let flags = model_flags(provider, model)?;
    let leading = crate::agents::harnesses::leading_arguments(provider);
    let launches = saved_launches(server, pane_pid, pane_start, provider, session)?;
    Ok(launches.iter().find_map(|(_, saved)| {
        let split = without(&saved.command, &flag_names(&flags), &leading)?;
        Some(split.taken)
    }))
}

/// Puts `earlier`, a [`model_arguments`], back in the agent's saved launch in
/// place of `model`.
pub fn restore_model(
    server: &str,
    pane_pid: u32,
    pane_start: &str,
    provider: &str,
    session: &str,
    model: &str,
    earlier: &[String],
) -> Result<()> {
    let flags = model_flags(provider, model)?;
    for (path, saved) in saved_launches(server, pane_pid, pane_start, provider, session)? {
        rewrite(&path, saved, &flag_names(&flags), earlier)?;
    }
    Ok(())
}

fn model_flags(provider: &str, model: &str) -> Result<Vec<String>> {
    let choice = crate::agents::harnesses::Choice {
        model: Some(model.into()),
        effort: None,
    };
    crate::agents::harnesses::arguments(provider, &choice)
}

/// The names of `arguments`' `--name=value` flags.
fn flag_names(arguments: &[String]) -> Vec<&str> {
    arguments
        .iter()
        .filter_map(|argument| argument.split_once('=').map(|(name, _)| name))
        .collect()
}

/// The launches a restore of the agent may repeat, each with its file.
fn saved_launches(
    server: &str,
    pane_pid: u32,
    pane_start: &str,
    provider: &str,
    session: &str,
) -> Result<Vec<(PathBuf, SavedLaunch)>> {
    let mut paths = vec![process_launch_path(server, pane_pid, pane_start)?];
    if safe_session_id(session) {
        paths.push(conversation_launch_path(provider, session)?);
    }
    let mut launches = Vec::new();
    for path in paths {
        if let Some(saved) = read_private_json::<SavedLaunch>(&path)?
            && saved.provider == provider
            && saved.session.as_deref().is_none_or(|id| id == session)
        {
            launches.push((path, saved));
        }
    }
    Ok(launches)
}

/// Saves `saved` with `arguments` in place of its flags of these `names`.
/// False under a session profile, which keeps its own.
fn rewrite(
    path: &Path,
    mut saved: SavedLaunch,
    names: &[&str],
    arguments: &[String],
) -> Result<bool> {
    let leading = crate::agents::harnesses::leading_arguments(&saved.provider);
    let Some(command) = rechosen(&saved.command, names, arguments, &leading) else {
        return Ok(false);
    };
    validate_launch(
        &saved.cwd,
        &command.iter().map(String::as_str).collect::<Vec<_>>(),
    )?;
    saved.command = command;
    save_launch_value(path, &saved)?;
    Ok(true)
}

/// `command` with `chosen` in place of its flags of these `names`.
fn rechosen(
    command: &[String],
    names: &[&str],
    chosen: &[String],
    leading: &[String],
) -> Option<Vec<String>> {
    let Split { mut kept, at, .. } = without(command, names, leading)?;
    kept.splice(at..at, chosen.iter().cloned());
    Some(kept)
}

/// A command parted from some of its flags.
struct Split {
    kept: Vec<String>,
    taken: Vec<String>,
    /// Where in `kept` the first of `taken` stood, or right after the
    /// executable and the leading arguments its configured command gives it.
    at: usize,
}

/// `command` parted from its flags of these `names`, `=` or two-argument;
/// `None` under a session profile.
fn without(command: &[String], names: &[&str], leading: &[String]) -> Option<Split> {
    let marker = format!("{}=", crate::agents::session_profiles::MARKER);
    if command.iter().any(|arg| arg.starts_with(&marker)) {
        return None;
    }
    let executable = if command.first().is_some_and(|value| value == "env") {
        command
            .iter()
            .enumerate()
            .skip(2)
            .find(|(_, value)| !value.contains('='))?
            .0
    } else {
        0
    };
    let executable = match command.get(executable + 1..) {
        Some(rest) if !leading.is_empty() && rest.starts_with(leading) => {
            executable + leading.len()
        }
        _ => executable,
    };
    let (mut kept, mut taken) = (Vec::with_capacity(command.len()), Vec::new());
    let mut at = None;
    let mut arguments = command.iter().enumerate();
    while let Some((index, argument)) = arguments.next() {
        let name = argument
            .split_once('=')
            .map_or(argument.as_str(), |(name, _)| name);
        if index > executable && names.contains(&name) {
            at.get_or_insert(kept.len());
            taken.push(argument.clone());
            if !argument.contains('=') {
                taken.extend(arguments.next().map(|(_, value)| value.clone()));
            }
            continue;
        }
        kept.push(argument.clone());
    }
    let at = at.unwrap_or(executable + 1);
    Some(Split { kept, taken, at })
}

/// Saves a launch of `command` for the pane root process `pid`.
#[cfg(test)]
pub(super) fn save_for_test(server: &str, pid: u32, start: &str, provider: &str, command: &[&str]) {
    let saved = SavedLaunch {
        provider: provider.into(),
        cwd: "/".into(),
        command: command.iter().map(|value| (*value).into()).collect(),
        session: None,
        resumed: None,
        launched_by: None,
        scheduled_by: None,
        logins: Vec::new(),
        login: None,
    };
    save_launch_value(&process_launch_path(server, pid, start).unwrap(), &saved).unwrap();
}

/// Records what launched what `receipt` started.
pub fn record_origin<H: Terminal + ?Sized>(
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
    receipt: Option<crate::agents::master_start::Receipt>,
}

impl ResumeGuard {
    fn acquire<H: Terminal + ?Sized>(host: &H, provider: &str, session: &str) -> Result<Self> {
        ensure!(safe_session_id(session), "Missing safe resume conversation");
        // A conversation runs once, wherever it is shown.
        let mut guard = Self::at(&resume_store()?, &launch_key(&[provider, session]))?;
        guard.session = session.into();
        let mut panes = host.panes()?;
        let unplaced = crate::agents::discovery::Monitor::default().refresh(&mut panes);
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
                && meta.uid() == vendetta_protocol_rt::process::uid()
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
                    .is_some_and(crate::agents::master_start::Receipt::exited),
                "Conversation launch is live or uncertain; refusing duplicate resume"
            );
        }
        Ok(guard)
    }

    fn claim(&self) -> Result<()> {
        save_launch_value(&self.path, &ResumeIntent { receipt: None })
    }

    fn record<H: Terminal + ?Sized>(&self, host: &H, receipt: &LaunchReceipt) -> Result<()> {
        let receipt = host.master_receipt(&receipt.location())?;
        save_launch_value(
            &self.path,
            &ResumeIntent {
                receipt: Some(receipt),
            },
        )
    }
}

struct RememberLaunch<'a> {
    provider: &'a str,
    cwd: &'a str,
    destination: LaunchDestination<'a>,
    command: &'a [&'a str],
    base_len: usize,
    resume: Option<&'a ResumeGuard>,
    saved: Option<(
        &'a [vendetta_protocol::rpc::ui::AgentLogin],
        Option<vendetta_protocol::rpc::ui::AgentLogin>,
    )>,
}

fn remember_launch<H: Terminal + ?Sized>(
    host: &H,
    launch: RememberLaunch<'_>,
) -> Result<LaunchReceipt> {
    let RememberLaunch {
        provider,
        cwd,
        destination,
        command,
        base_len,
        resume,
        saved,
    } = launch;
    crate::agents::above::above().launch_ready(provider)?;
    // The logins a resume took before, else this launch's.
    let taken = match saved {
        Some((saved, login)) => crate::agents::logins::overlay(provider, saved, login),
        None => crate::agents::logins::current(provider),
    };
    let logins = &taken.logins;
    // The coordinator's proxies, as they are now: never kept with the launch.
    let mut environment = crate::agents::above::above().launch_environment(provider, logins);
    environment.extend(crate::agents::logins::pick_marker(&taken));
    let shared = crate::agents::above::above().launch_arguments(provider, logins);
    let mut launched = crate::agents::launch::launch_command(&environment, command);
    launched.extend(shared.iter().map(String::as_str));
    let receipt = command_with_resume(host, cwd, destination, &launched, resume)?;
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
        logins: crate::agents::logins::wire(logins),
        login: taken.pick(),
    };
    save_launch_value(
        &process_launch_path(&root.server, root.pane_pid, &root.pane_start)?,
        &saved,
    )?;
    Ok(receipt)
}

pub fn validate_idle_restore(
    entry: &crate::agents::history::Entry,
    pane_pid: u32,
    pane_start: &str,
    persist: bool,
) -> Result<()> {
    ensure!(
        safe_session_id(&entry.session_id),
        "missing durable session identity"
    );
    if let Some(provider) = vendetta_base::harnesses::id_of(&entry.provider) {
        crate::agents::harnesses::verify_resume(
            provider,
            &entry.session_id,
            &entry.session_file,
            &entry.cwd,
        )?;
    }
    let original = process_launch_path(&entry.server, pane_pid, pane_start)?;
    let mut saved = read_private_json::<SavedLaunch>(&original)?
        .context("missing durable launch arguments/environment")?;
    saved.validate(entry)?;
    saved.validate_profile(crate::agents::session_profiles::restore(entry)?)?;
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

/// The logins a resume of `entry` starts on: those its launch kept, else
/// its harness's defaults.
pub fn resumed_logins(entry: &crate::agents::history::Entry) -> crate::agents::logins::Taken {
    let saved = process_launch_path(&entry.server, entry.pid, &entry.process_start)
        .ok()
        .and_then(|path| read_private_json::<SavedLaunch>(&path).ok().flatten());
    match saved {
        Some(saved) => crate::agents::logins::overlay(&entry.provider, &saved.logins, saved.login),
        None => crate::agents::logins::default_taken(&entry.provider),
    }
}

pub fn restore<H: Terminal + ?Sized>(
    host: &H,
    entry: &crate::agents::history::Entry,
) -> Result<LaunchReceipt> {
    let mut entry = entry.clone();
    crate::agents::harness::recover_metadata(&mut entry)?;
    let server = host.server_key()?;
    ensure!(
        !server.is_empty()
            && (entry.server.is_empty()
                || crate::agents::history::server_namespace(&server)
                    == crate::agents::history::server_namespace(&entry.server)),
        "This history belongs to a different tmux socket"
    );
    let guard = ResumeGuard::acquire(host, &entry.provider, &entry.session_id)?;
    // The owner's workflows, as they stand now, for a harness that takes
    // them at launch: never saved, so each resume composes them again.
    let conversation =
        vendetta_protocol::conversation_key("", &entry.provider, 0, "", &entry.session_id);
    let carried = crate::agents::above::above().launch_instructions(
        &entry.provider,
        &entry.project,
        &conversation,
    );
    let instructions: Vec<&str> = carried
        .iter()
        .flat_map(|(arguments, _)| arguments.iter().map(String::as_str))
        .collect();
    if let Some(saved) = read_private_json::<SavedLaunch>(&process_launch_path(
        &entry.server,
        entry.pid,
        &entry.process_start,
    )?)? {
        saved.validate_profile(crate::agents::session_profiles::restore(&entry)?)?;
        saved.validate(&entry)?;
        let resume = resume_arguments(&entry)?;
        let mut command: Vec<_> = saved.command.iter().map(String::as_str).collect();
        let base_len = command.len();
        command.extend_from_slice(&instructions);
        command.extend(resume.iter().map(String::as_str));
        validate_launch(&saved.cwd, &command)?;
        let receipt = remember_launch(
            host,
            RememberLaunch {
                provider: &entry.provider,
                cwd: &saved.cwd,
                destination: LaunchDestination::New {
                    name: &entry.project,
                },
                command: &command,
                base_len,
                resume: Some(&guard),
                saved: Some((&saved.logins, saved.login)),
            },
        )?;
        guard.record(host, &receipt)?;
        if let Some((_, digest)) = &carried {
            crate::agents::above::above().carried(&conversation, digest);
        }
        // What launched it is not worth failing a restore.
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
    let provider = vendetta_base::harnesses::id_of(&entry.provider)
        .with_context(|| format!("Cannot restore unknown provider: {}", entry.provider))?;
    let policy = crate::agents::harnesses::policy(provider)?;
    let program = crate::agents::harnesses::program(provider, Path::new(&entry.cwd))?;
    let profile = crate::agents::session_profiles::restore(&entry)?;
    let profile_arguments = profile
        .as_ref()
        .map(|(_, profile)| crate::agents::session_profiles::arguments(profile))
        .transpose()?
        .unwrap_or_default();
    let profile_environment = profile
        .as_ref()
        .map(|(token, _)| format!("{}={token}", crate::agents::session_profiles::MARKER));
    let mut command = Vec::new();
    policy.append_command(&mut command, &program, profile_environment.as_deref());
    command.extend(profile_arguments.iter().map(String::as_str));
    let base_len = command.len();
    command.extend_from_slice(&instructions);
    command.extend(resume.iter().map(String::as_str));
    let receipt = remember_launch(
        host,
        RememberLaunch {
            provider: &entry.provider,
            cwd: &entry.cwd,
            destination: LaunchDestination::New {
                name: &entry.project,
            },
            command: &command,
            base_len,
            resume: Some(&guard),
            saved: None,
        },
    )?;
    guard.record(host, &receipt)?;
    if let Some((_, digest)) = &carried {
        crate::agents::above::above().carried(&conversation, digest);
    }
    Ok(receipt)
}

/// Start a native agent pane without changing the selected window or pane.
/// The configured session names the real project session.
pub fn scheduled<H: Terminal + ?Sized>(
    host: &H,
    provider: &str,
    cwd: &str,
    session: &str,
    arguments: &[&str],
    session_id: Option<&str>,
) -> Result<LaunchReceipt> {
    let guard = session_id
        .map(|id| ResumeGuard::acquire(host, provider, id))
        .transpose()?;
    let destination = LaunchDestination::New { name: session };
    if let Some(id) = session_id
        && let Some(saved) =
            read_private_json::<SavedLaunch>(&conversation_launch_path(provider, id)?)?
    {
        ensure!(
            provider == saved.provider && saved.session.as_deref() == Some(id) && saved.cwd == cwd,
            "Scheduled resume differs from original launch"
        );
        saved.validate_profile(crate::agents::session_profiles::lookup(provider, id, None)?)?;
        let mut command: Vec<_> = saved.command.iter().map(String::as_str).collect();
        let base_len = command.len();
        command.extend_from_slice(arguments);
        validate_launch(cwd, &command)?;
        let guard = guard.as_ref().context("Missing resume guard")?;
        let receipt = remember_launch(
            host,
            RememberLaunch {
                provider,
                cwd,
                destination,
                command: &command,
                base_len,
                resume: Some(guard),
                saved: Some((&saved.logins, saved.login)),
            },
        )?;
        guard.record(host, &receipt)?;
        return Ok(receipt);
    }
    let profile = session_id
        .map(|id| crate::agents::session_profiles::lookup(provider, id, None))
        .transpose()?
        .flatten();
    let policy = crate::agents::harnesses::policy(provider)?;
    let program = crate::agents::harnesses::program(provider, Path::new(cwd))?;
    let environment = profile
        .as_ref()
        .map(|(token, _)| format!("{}={token}", crate::agents::session_profiles::MARKER));
    let profile_arguments = profile
        .as_ref()
        .map(|(_, profile)| crate::agents::session_profiles::arguments(profile))
        .transpose()?
        .unwrap_or_default();
    let mut command = Vec::with_capacity(
        4 + policy.environment.len()
            + policy.arguments.len()
            + profile_arguments.len()
            + arguments.len(),
    );
    policy.append_command(&mut command, &program, environment.as_deref());
    command.extend(profile_arguments.iter().map(String::as_str));
    let base_len = command.len();
    command.extend_from_slice(arguments);
    validate_launch(cwd, &command)?;
    let receipt = remember_launch(
        host,
        RememberLaunch {
            provider,
            cwd,
            destination,
            command: &command,
            base_len,
            resume: guard.as_ref(),
            saved: None,
        },
    )?;
    if let Some(guard) = &guard {
        guard.record(host, &receipt)?;
    }
    Ok(receipt)
}

/// Resume a project file's declared agent: its exact conversation, in its
/// project's Agents window, with the model and effort its file names now.
pub fn declared<H: Terminal + ?Sized>(
    host: &H,
    provider: &str,
    cwd: &str,
    project: &str,
    choice: &crate::agents::harnesses::Choice,
    session_id: &str,
) -> Result<LaunchReceipt> {
    let guard = ResumeGuard::acquire(host, provider, session_id)?;
    // The transcript's own working directory: a declared agent resumes
    // wherever its conversation began.
    let located = crate::agents::harness::sessions::locate(provider, session_id, None)?
        .context("Its conversation's transcript is gone")?;
    let file = located.path.to_str().context("Non-UTF8 session file")?;
    let resume = crate::agents::harnesses::resume(provider, session_id, file, &located.cwd)?;
    let policy = crate::agents::harnesses::policy(provider)?;
    let program = crate::agents::harnesses::program(provider, Path::new(cwd))?;
    let chosen = crate::agents::harnesses::arguments(provider, choice)?;
    let mut command = Vec::new();
    policy.append_command(&mut command, &program, None);
    command.extend(chosen.iter().map(String::as_str));
    let base_len = command.len();
    command.extend(resume.iter().map(String::as_str));
    validate_launch(cwd, &command)?;
    // From here the host was asked to launch: an error is no proof nothing ran.
    let uncertain = |error| vendetta_scheduler::uncertain(error, serde_json::Value::Null);
    let receipt = remember_launch(
        host,
        RememberLaunch {
            provider,
            cwd,
            destination: LaunchDestination::New { name: project },
            command: &command,
            base_len,
            resume: Some(&guard),
            saved: None,
        },
    )
    .map_err(uncertain)?;
    guard.record(host, &receipt).map_err(uncertain)?;
    Ok(receipt)
}

/// Resolve an exact selected session to its real project name, or use a name
/// directly. A stale exact selection never falls back to another project.
/// `choice`'s model and effort are part of the launch a restore repeats;
/// `arguments` are this launch's alone.
pub fn agent<H: Terminal + ?Sized>(
    host: &H,
    provider: &str,
    cwd: &str,
    destination: LaunchDestination<'_>,
    choice: &crate::agents::harnesses::Choice,
    arguments: &[&str],
) -> Result<LaunchReceipt> {
    let policy = crate::agents::harnesses::policy(provider)?;
    let program = crate::agents::harnesses::program(provider, Path::new(cwd))?;
    let chosen = crate::agents::harnesses::arguments(provider, choice)?;
    let mut command = Vec::with_capacity(
        3 + policy.environment.len() + policy.arguments.len() + chosen.len() + arguments.len(),
    );
    policy.append_command(&mut command, &program, None);
    command.extend(chosen.iter().map(String::as_str));
    let base_len = command.len();
    command.extend_from_slice(arguments);
    remember_launch(
        host,
        RememberLaunch {
            provider,
            cwd,
            destination,
            command: &command,
            base_len,
            resume: None,
            saved: None,
        },
    )
}

pub fn profile<H: Terminal + ?Sized>(
    host: &H,
    provider: &str,
    cwd: &str,
    destination: LaunchDestination<'_>,
    profile: &crate::agents::session_profiles::Profile,
    choice: &crate::agents::harnesses::Choice,
    extra: &[&str],
) -> Result<LaunchReceipt> {
    ensure!(
        provider == profile.provider.as_str(),
        "Session capability profile provider does not match launch provider"
    );
    ensure!(
        profile.model.is_none() || choice.model.is_none(),
        "The session profile names the model already"
    );
    let chosen = crate::agents::harnesses::arguments(provider, choice)?;
    let arguments = crate::agents::session_profiles::arguments(profile)?;
    let policy = crate::agents::harnesses::policy(provider)?;
    let program = crate::agents::harnesses::program(provider, Path::new(cwd))?;
    // Persist before any launch side effect. A lost receipt must never erase
    // the launch contract; the inherited marker is recorded by lifecycle discovery.
    let token = crate::agents::session_profiles::prepare(profile)?;
    let environment = format!("{}={token}", crate::agents::session_profiles::MARKER);
    let mut command = Vec::with_capacity(
        4 + policy.environment.len()
            + policy.arguments.len()
            + chosen.len()
            + arguments.len()
            + extra.len(),
    );
    policy.append_command(&mut command, &program, Some(&environment));
    // The profile's arguments end the restored command, which checks them.
    command.extend(chosen.iter().map(String::as_str));
    command.extend(arguments.iter().map(String::as_str));
    let base_len = command.len();
    command.extend_from_slice(extra);
    let mut receipt = remember_launch(
        host,
        RememberLaunch {
            provider,
            cwd,
            destination,
            command: &command,
            base_len,
            resume: None,
            saved: None,
        },
    )?;
    receipt.launch_token = Some(token);
    Ok(receipt)
}

/// Launch argv directly, sharing the exact placement and background semantics
/// of provider launches. The env prefix guarantees tmux never uses a shell.
pub fn command<H: Terminal + ?Sized>(
    host: &H,
    cwd: &str,
    destination: LaunchDestination<'_>,
    command: &[&str],
) -> Result<LaunchReceipt> {
    command_with_resume(host, cwd, destination, command, None)
}

fn command_with_resume<H: Terminal + ?Sized>(
    host: &H,
    cwd: &str,
    destination: LaunchDestination<'_>,
    command: &[&str],
    resume: Option<&ResumeGuard>,
) -> Result<LaunchReceipt> {
    let project = host.launch_project(&destination)?;
    let guard = master_guard(host, &project, cwd)?;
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

/// A launch into the Master's folder in its project is the Master's, under
/// its single-launch fence; any other in Chats is an ordinary chat.
fn master_guard<H: Terminal + ?Sized>(
    host: &H,
    project: &str,
    cwd: &str,
) -> Result<Option<crate::agents::master_start::Guard>> {
    let master = crate::agents::master_start::project(host.socket())?;
    if crate::agents::master_start::is_master(master, project, cwd) {
        Ok(Some(crate::agents::master_start::Guard::acquire(
            host.socket(),
            project,
        )?))
    } else {
        Ok(None)
    }
}

/// Caller already holds the shared durable lock (automatic startup uses
/// this entry point to avoid acquiring the same lock twice).
pub fn master_command<H: Terminal + ?Sized>(
    host: &H,
    guard: &crate::agents::master_start::Guard,
    project: &str,
    cwd: &str,
    destination: LaunchDestination<'_>,
    command: &[&str],
) -> Result<LaunchReceipt> {
    master_command_with_resume(host, guard, project, cwd, destination, command, None)
}

fn master_command_with_resume<H: Terminal + ?Sized>(
    host: &H,
    guard: &crate::agents::master_start::Guard,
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

pub(super) fn ensure_master_absent<H: Terminal + ?Sized>(host: &H, project: &str) -> Result<()> {
    let mut panes = host.panes()?;
    crate::agents::discovery::Monitor::default().refresh(&mut panes);
    let processes = crate::agents::discovery::processes();
    ensure!(
        processes.contains_key(&std::process::id()),
        "Master process discovery unavailable; refusing launch"
    );
    ensure_master_panes_absent(project, panes.iter(), &processes)
}

/// Observation may settle only the exact recorded launch after its provider
/// has a ready conversation. Contention or errors keep the durable fence;
/// discovery must never adopt a different process or replay a launch.
pub fn observe_master_start<H: Terminal + ?Sized>(host: &H, _server: &str, panes: &[Pane]) {
    let Ok(Some(project)) = crate::agents::master_start::project(host.socket()) else {
        return;
    };
    let mut agents = panes
        .iter()
        .filter(|pane| !pane.dead && pane.project() == project)
        .flat_map(|pane| pane.agents.iter().map(move |agent| (pane, agent)))
        .filter(|(_, agent)| vendetta_protocol_rt::is_master_directory(&agent.cwd));
    let Some((pane, agent)) = agents.next() else {
        return;
    };
    if agents.next().is_some()
        || agent.session_id.is_empty()
        || agent.question_pending
        || !matches!(
            agent.state,
            crate::agents::discovery::State::Input | crate::agents::discovery::State::Idle
        )
        || crate::agents::discovery::process_start(agent.pid).is_empty()
    {
        return;
    }
    let Ok(guard) = crate::agents::master_start::Guard::acquire(host.socket(), project) else {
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

/// Whether a pane of the Master's `project` is the Master's: an agent of it
/// runs in the Master's folder, or, with none known, the pane is there.
pub fn master_pane(project: &str, pane: &Pane) -> bool {
    pane.project() == project
        && if pane.agents.is_empty() {
            vendetta_protocol_rt::is_master_directory(&pane.cwd)
        } else {
            pane.agents
                .iter()
                .any(|agent| vendetta_protocol_rt::is_master_directory(&agent.cwd))
        }
}

/// A snapshot agent is authoritative even when tmux reports a shell. Without
/// an agent identity, only a verified empty shell is safe: a child or non-shell
/// root can be a provider still starting, or one whose identity was lost.
/// Chats' other panes are its chats, never the Master's.
pub fn ensure_master_panes_absent<'a>(
    project: &str,
    panes: impl Iterator<Item = &'a Pane>,
    processes: &std::collections::HashMap<u32, (u32, String)>,
) -> Result<()> {
    for pane in panes.filter(|pane| !pane.dead && master_pane(project, pane)) {
        ensure!(
            pane.agents.is_empty(),
            "Master project {project} already has a live agent in {}; use the current Master rather than launching or restoring another conversation",
            pane.id
        );
        let (_, command) = processes
            .get(&pane.pid)
            .context("Master pane process identity unavailable; inspect it before retrying")?;
        ensure!(
            crate::terminals::terminal::is_shell(command)
                && !processes.values().any(|(parent, _)| *parent == pane.pid),
            "Master project {project} has a live or unidentified process in {}; inspect the current Master before launching or restoring another conversation",
            pane.id
        );
    }
    Ok(())
}

/// Place a checked launch, its harness readying the workspace first:
/// Vendetta launches are explicit, so a new project does not stop at a
/// harness's trust dialog.
fn place<H: Terminal + ?Sized>(
    host: &H,
    cwd: &str,
    destination: LaunchDestination<'_>,
    command: &[&str],
) -> Result<LaunchReceipt> {
    if let Some(provider) = launches(command) {
        crate::agents::harnesses::prepare(&provider, cwd)?;
    }
    host.place(cwd, destination, command)
}

/// The harness `command` starts: the one whose executable it runs, past any
/// `env [--] NAME=value…` prefix.
fn launches(command: &[&str]) -> Option<vendetta_protocol::ProviderId> {
    let executable = command.iter().find(|arg| {
        !arg.contains('=')
            && **arg != "--"
            && Path::new(arg).file_name().is_none_or(|name| name != "env")
    })?;
    let name = vendetta_harness::detect::process_name(executable)?;
    crate::agents::harness::detect::named(&name).map(|harness| harness.id().clone())
}

/// `command` with the proxies' launch environment before it, as a host launches it.
pub fn launch_command<'a>(environment: &'a [String], command: &[&'a str]) -> Vec<&'a str> {
    if environment.is_empty() {
        return command.to_vec();
    }
    let mut out = Vec::with_capacity(command.len() + environment.len() + 2);
    out.extend(["env", "--"]);
    out.extend(environment.iter().map(String::as_str));
    out.extend_from_slice(command);
    out
}

#[cfg(test)]
mod tests;
