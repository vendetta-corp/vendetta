//! How the core launches and restores agents in a host: provider commands
//! and profiles, the durable launch journal that lets an exited conversation
//! resume exactly, and the Master's single-launch fence. The host only places
//! a command in a pane and reports which process started there.
use crate::agents::harness::{resume_arguments, safe_session_id};
use crate::terminals::terminal::{LaunchDestination, LaunchReceipt, Pane, Terminal};
use anyhow::{Context, Result, bail, ensure};
use flags::ChoiceFlags;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use vendetta_protocol::rpc::homes::ChatLaunch;

pub(crate) mod flags;

#[derive(Deserialize, Serialize)]
struct SavedLaunch {
    provider: String,
    cwd: String,
    /// What it started with.
    command: Vec<String>,
    /// This launch's own arguments, which a resume repeats after what the
    /// host's configuration gives every launch: its model and effort, as last
    /// changed, and its session profile's. Unknown for one saved before they
    /// were kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    own: Option<Vec<String>>,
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
    /// That login was picked for the conversation as it ran ([`switch`]): it
    /// goes along to another computer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    picked: bool,
    /// It ran without a terminal, and comes back so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    headless: bool,
}

impl SavedLaunch {
    /// Takes the folder its conversation was given since, which a resume starts in.
    fn follow(&mut self, provider: &str, session: &str) -> Result<()> {
        if let Some(cwd) = crate::agents::folders::saved(provider, session)? {
            self.cwd = cwd;
        }
        Ok(())
    }

    fn validate(&self, entry: &crate::agents::history::Entry) -> Result<()> {
        ensure!(
            self.provider == entry.provider
                && self.cwd == entry.cwd
                && (self.session.as_deref().is_none_or(|id| id == entry.session_id)
                    // Noted as its process ended, in the conversation it went on to.
                    || crate::agents::history::went_on(entry)),
            "original launch provider/cwd/conversation changed"
        );
        validate_launch(
            &self.cwd,
            &self.command.iter().map(String::as_str).collect::<Vec<_>>(),
        )?;
        Ok(())
    }

    /// The session profile's marker its launch carried.
    fn profile_marker(&self) -> Option<&str> {
        let marker = format!("{}=", crate::agents::session_profiles::MARKER);
        self.command
            .iter()
            .map(String::as_str)
            .find(|argument| argument.starts_with(&marker))
    }

    /// This launch's own arguments. One saved before they were kept has them
    /// among those it was configured with then: only what can be its own is
    /// taken, a model, an effort, and `profile`, what its session profile gives.
    fn own(&self, configured: &[String], flags: &ChoiceFlags, profile: &[String]) -> Vec<String> {
        if let Some(own) = &self.own {
            return own.clone();
        }
        let assigned = self.command.first().is_some_and(|value| value == "env");
        let mut arguments = self.command.as_slice();
        if assigned {
            arguments = arguments.get(2..).unwrap_or_default();
            while arguments.first().is_some_and(|value| value.contains('=')) {
                arguments = &arguments[1..];
            }
        }
        arguments = arguments.get(1..).unwrap_or_default();
        arguments = arguments.strip_suffix(profile).unwrap_or(arguments);
        // A model still configured is no pick: it goes once it is configured no more.
        let (still, _) = flags.split(configured);
        let (mut own, _) = flags.split(arguments);
        if let Some(rest) = own.strip_prefix(&still[..]) {
            own = rest.to_vec();
        }
        own.extend_from_slice(profile);
        own
    }

    /// What a resume runs: the program, arguments, and environment this host
    /// configures for the harness now, then the launch's own, `profile`
    /// among them; and where those begin.
    fn repeated(&self, profile: &[String]) -> Result<(Vec<String>, usize)> {
        let provider = vendetta_base::harnesses::id_of(&self.provider)
            .with_context(|| format!("Cannot resume unknown provider: {}", self.provider))?;
        let policy = crate::agents::harnesses::policy(provider)?;
        let program = crate::agents::harnesses::program(provider, Path::new(&self.cwd))?;
        let own = self.own(&policy.arguments, &ChoiceFlags::of(provider)?, profile);
        let own = flags::still_taken(provider, own);
        Ok(self.repeated_with(&policy.beside(provider, &own)?, &program, own))
    }

    fn repeated_with(
        &self,
        policy: &crate::agents::harnesses::LaunchPolicy,
        program: &[String],
        own: Vec<String>,
    ) -> (Vec<String>, usize) {
        let mut command = Vec::new();
        policy.append_command(&mut command, program, self.profile_marker());
        let mut command: Vec<String> = command.into_iter().map(str::to_owned).collect();
        let configured = command.len();
        command.extend(own);
        (command, configured)
    }

    /// The arguments its session profile gives, checked to be the one it
    /// started under.
    fn validate_profile(
        &self,
        profile: Option<(String, crate::agents::session_profiles::Profile)>,
    ) -> Result<Vec<String>> {
        let recorded = self
            .profile_marker()
            .and_then(|marker| marker.split_once('='))
            .map(|(_, token)| token);
        let Some((token, profile)) = profile else {
            ensure!(
                recorded.is_none(),
                "Original session capability profile is unavailable"
            );
            return Ok(Vec::new());
        };
        let arguments = crate::agents::session_profiles::arguments(&profile)?;
        ensure!(
            recorded == Some(token.as_str()) && self.command.ends_with(&arguments),
            "Original session capability profile changed"
        );
        Ok(arguments)
    }
}

pub(super) fn resume_store() -> Result<PathBuf> {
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

pub(super) fn launch_key(parts: &[&str]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.len().to_le_bytes());
        hash.update(part.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

pub(super) fn save_launch_value(path: &Path, value: &impl Serialize) -> Result<()> {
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

pub(super) fn read_private_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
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
    let mut paths = vec![process_launch_path(server, pane_pid, pane_start)?];
    if safe_session_id(session) {
        paths.push(conversation_launch_path(provider, session)?);
    }
    let mut changed = false;
    for path in paths {
        let Some(mut saved) = read_private_json::<SavedLaunch>(&path)? else {
            continue;
        };
        if saved.provider != provider || saved.session.as_deref().is_some_and(|id| id != session) {
            continue;
        }
        // A session profile keeps its own.
        if saved.profile_marker().is_some() {
            continue;
        }
        let configured = crate::agents::harnesses::policy(provider)?.arguments;
        let flags = ChoiceFlags::of(provider)?;
        let own = saved.own(&configured, &flags, &[]);
        let own = flags.clone().fitting(provider, own, &chosen)?;
        saved.own = Some(rechosen(&own, &chosen, flags));
        save_launch_value(&path, &saved)?;
        changed = true;
    }
    Ok(changed)
}

/// A launch's `own` arguments with `chosen`, some of its harness's `flags`, in
/// place of the same flags in any form, where the first of those stood, else
/// first.
fn rechosen(own: &[String], chosen: &[String], flags: ChoiceFlags) -> Vec<String> {
    let flags = flags.given_by(chosen);
    let at = (0..own.len())
        .find(|&at| flags.leads(&own[at..]).is_some())
        .unwrap_or(0);
    let (_, mut kept) = flags.split(own);
    kept.splice(at..at, chosen.iter().cloned());
    kept
}

/// What a resume of `entry`, which ended here, starts its agent with, beside what this computer gives
/// each: nothing for one that Vendetta did not start.
pub fn of_ended(entry: &crate::agents::history::Entry) -> Result<ChatLaunch> {
    let provider = vendetta_base::harnesses::id_of(&entry.provider)
        .with_context(|| format!("Unknown provider: {}", entry.provider))?;
    let configured = crate::agents::harnesses::policy(provider)?.arguments;
    let flags = ChoiceFlags::of(provider)?;
    let path = process_launch_path(&entry.server, entry.pid, &entry.process_start)?;
    let Some(saved) = read_private_json::<SavedLaunch>(&path)? else {
        return Ok(ChatLaunch {
            choice: flags.split(&configured).0,
            others: entry.session_profile_id.is_some(),
            headless: false,
            login: None,
        });
    };
    let (own, others) = flags.split(&saved.own(&configured, &flags, &[]));
    // Its own choice, else the one this computer gives every launch, which another may not.
    let choice = match own.is_empty() {
        true => flags.split(&configured).0,
        false => own,
    };
    Ok(ChatLaunch {
        choice,
        others: !others.is_empty() || saved.profile_marker().is_some(),
        headless: saved.headless,
        login: saved.login.filter(|_| saved.picked),
    })
}

/// What `entry` was started with here, as saved; one Vendetta did not start begins as its harness's
/// program resumes a conversation.
fn started_with(entry: &crate::agents::history::Entry) -> Result<SavedLaunch> {
    let path = process_launch_path(&entry.server, entry.pid, &entry.process_start)?;
    if let Some(saved) = read_private_json(&path)? {
        return Ok(saved);
    }
    let program = crate::agents::harnesses::program(&entry.provider, Path::new(&entry.cwd))?;
    Ok(SavedLaunch {
        provider: entry.provider.clone(),
        cwd: entry.cwd.clone(),
        command: program,
        own: Some(Vec::new()),
        session: Some(entry.session_id.clone()),
        resumed: None,
        launched_by: None,
        scheduled_by: None,
        logins: Vec::new(),
        login: None,
        picked: false,
        headless: runs_headless(&entry.server),
    })
}

fn save_started_with(entry: &crate::agents::history::Entry, saved: &SavedLaunch) -> Result<()> {
    let path = process_launch_path(&entry.server, entry.pid, &entry.process_start)?;
    save_launch_value(&path, saved)?;
    let path = conversation_launch_path(&entry.provider, &entry.session_id)?;
    save_launch_value(&path, saved)
}

/// Whether the conversation of `entry` starts without a terminal.
pub fn is_headless(entry: &crate::agents::history::Entry) -> bool {
    comes_back_headless(&entry.server, entry.pid, &entry.process_start)
}

/// Whether what this process ran starts without a terminal: as it did, or was to since.
fn comes_back_headless(server: &str, pid: u32, start: &str) -> bool {
    let saved = process_launch_path(server, pid, start)
        .and_then(|path| read_private_json::<SavedLaunch>(&path));
    match saved {
        Ok(Some(saved)) => saved.headless,
        _ => runs_headless(server),
    }
}

fn runs_headless(server: &str) -> bool {
    vendetta_terminal::server_kind(server) == Some(crate::terminals::headless::KIND)
}

/// Refuses, before anything is stopped, to bring `entry` back without a terminal where it surely
/// would not run.
pub fn check_headless(entry: &crate::agents::history::Entry) -> Result<()> {
    let saved = started_with(entry)?;
    let profile = saved.validate_profile(crate::agents::session_profiles::restore(entry)?)?;
    let (command, _) = saved.repeated(&profile)?;
    let command: Vec<&str> = command.iter().map(String::as_str).collect();
    crate::terminals::headless::check(&entry.provider, &saved.cwd, &command)
}

/// What a conversation's next starts change to; what is absent stays.
#[derive(Clone, Debug, Default)]
pub struct Switch {
    /// Without a terminal, or in one.
    pub headless: Option<bool>,
    /// The logins it runs on.
    pub login: Option<crate::agents::logins::Taken>,
}

/// A [`Switch`] made, which can be taken back.
pub struct Switched(SavedLaunch);

/// Has the conversation of `entry` start as `to` says from now on.
pub fn switch(entry: &crate::agents::history::Entry, to: &Switch) -> Result<Switched> {
    let before = started_with(entry)?;
    let mut saved = started_with(entry)?;
    if let Some(headless) = to.headless {
        saved.headless = headless;
    }
    if let Some(taken) = &to.login {
        saved.logins = crate::agents::logins::wire(&taken.logins);
        saved.login = taken.pick();
        saved.picked = true;
    }
    let switched = Switched(before);
    if let Err(error) = save_started_with(entry, &saved) {
        let _ = switched.undo(entry);
        return Err(error);
    }
    Ok(switched)
}

impl Switched {
    /// It starts as it did before.
    pub fn undo(&self, entry: &crate::agents::history::Entry) -> Result<()> {
        save_started_with(entry, &self.0)
    }
}

/// Has the conversation of `entry`, which moves here, go on with the model and effort of `launch`,
/// in its kind, with a terminal or without, and on the login picked for it where that is served
/// here and `allowed`, and nothing else of it: whatever the other computer said, no other argument is taken. What
/// it was started with here before stays, beside those.
pub fn came_with(
    entry: &crate::agents::history::Entry,
    launch: &ChatLaunch,
    allowed: impl Fn(&str, &crate::agents::logins::Taken) -> bool,
) -> Result<()> {
    let provider = vendetta_base::harnesses::id_of(&entry.provider)
        .with_context(|| format!("Unknown provider: {}", entry.provider))?;
    let flags = ChoiceFlags::of(provider)?;
    let (choice, _) = flags.split(&launch.choice);
    let mut saved = started_with(entry)?;
    saved.headless = launch.headless;
    if let Some(login) = launch.login {
        let taken = crate::agents::logins::overlay(provider, &[], Some(login));
        let served = taken.pick() == Some(login)
            && crate::agents::logins::check_served(provider, &taken).is_ok()
            && allowed(provider, &taken);
        saved.logins = Vec::new();
        saved.login = served.then_some(login);
        saved.picked = served;
    }
    // A session profile keeps its own.
    if saved.profile_marker().is_none() {
        let configured = crate::agents::harnesses::policy(provider)?.arguments;
        let own = saved.own(&configured, &flags, &[]);
        saved.own = Some(rechosen(&own, &choice, flags));
    }
    save_started_with(entry, &saved)
}

/// Records what launched what `receipt` started.
pub fn record_origin<H: Terminal + ?Sized>(
    host: &H,
    receipt: &LaunchReceipt,
    origin: &Origin,
) -> Result<()> {
    let root = host.launched(receipt)?;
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

/// The variable a fenced launch's processes carry its mark in ([`Claim`]).
const START: &str = "VENDETTA_START";
/// How long after its claim a launch may still bring up its process: longer than a terminal or a
/// keeper is given for one, shorter than what waits between two starts for the same message.
const SETTLES: std::time::Duration = std::time::Duration::from_secs(45);

/// Shared by TUI restore and scheduler resume. Unknown launch outcomes remain
/// fenced across restarts, until what they started exited or surely never ran.
struct ResumeGuard {
    _lock: File,
    path: PathBuf,
    session: String,
    /// What this launch's processes carry.
    mark: String,
    /// Whether this launch may have started something.
    claimed: std::cell::Cell<bool>,
    known: Known,
}

#[derive(Deserialize, Serialize)]
struct ResumeIntent {
    /// What the launch started; none while that is not known.
    receipt: Option<crate::agents::master_start::Receipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claim: Option<Claim>,
}

/// A launch about to be made, by which its processes are found should its outcome stay unknown.
#[derive(Deserialize, Serialize)]
struct Claim {
    boot: String,
    at_ms: i64,
    mark: String,
}

/// What runs and is known not to be the start in question.
#[derive(Default)]
struct Known {
    /// The terminals' servers: one a launch brought up keeps that launch's arguments.
    servers: Vec<u32>,
    /// The agents of another conversation.
    others: Vec<u32>,
}

impl Claim {
    /// Refuses while a process of this launch of `provider` runs, or may still come up.
    fn over(&self, provider: &str, known: &Known) -> Result<()> {
        use vendetta_protocol_rt::process;
        let boot = process::boot_id();
        if !boot.is_empty() && !self.boot.is_empty() && boot != self.boot {
            return Ok(());
        }
        let settles = vendetta_protocol::deadline("RESUME_SETTLES", SETTLES);
        ensure!(
            vendetta_protocol::now_ms_i64() >= self.at_ms + settles.as_millis() as i64,
            "This conversation was being started a moment ago and may still come up; try again in a minute"
        );
        let processes = crate::agents::discovery::processes();
        ensure!(
            processes.contains_key(&std::process::id()),
            "Whether this conversation still runs can't be read; try again"
        );
        let runs = processes.iter().find(|(pid, (parent, name))| {
            **pid != std::process::id()
                && !known.servers.contains(pid)
                && !process::zombie(**pid)
                && self.may_run(provider, **pid, name, || {
                    // What an agent of this harness started itself is judged by that agent.
                    known.others.contains(pid)
                        || processes
                            .get(parent)
                            .is_some_and(|(_, name)| is_agent(provider, *parent, name))
                })
                && !shared(**pid, &processes)
        });
        if let Some((pid, (_, name))) = runs {
            bail!(
                "Process {pid} ({name}), from an earlier start of this conversation, may still run it; end it, then resume again"
            );
        }
        Ok(())
    }

    /// Whether process `pid` carries this launch's mark, or hides what it carries and may be the
    /// agent of `provider` it started: one begun since, and not `another`'s.
    fn may_run(
        &self,
        provider: &str,
        pid: u32,
        name: &str,
        another: impl FnOnce() -> bool,
    ) -> bool {
        use vendetta_protocol_rt::process;
        let line = process::command_line(pid).unwrap_or_default();
        // A command still to start the agent has the mark among its arguments, or within one.
        let mark = format!("{START}={}", self.mark);
        let marked = |text: &[u8]| text.windows(mark.len()).any(|at| at == mark.as_bytes());
        if marked(&line) {
            return true;
        }
        // A Mac gives an empty one for a program it protects.
        if let Some(environment) = process::environment(pid).filter(|it| !it.is_empty()) {
            return marked(&environment);
        }
        is_agent(provider, pid, name)
            // One that hides itself reads as root's.
            && process::owner(pid).is_none_or(|owner| owner == 0 || owner == process::uid())
            && process::started_ms(&process::process_start(pid))
                .is_none_or(|started| started + 1_000 >= self.at_ms)
            && !another()
    }
}

/// Whether `pid` is the server a harness's agents share, or runs under it. That one outlives the
/// agent that started it, and a resume is its client; the like that a keeper holds is an agent.
fn shared(pid: u32, processes: &std::collections::HashMap<u32, (u32, String)>) -> bool {
    use crate::agents::harness::detect;
    std::iter::successors(Some(pid), |at| processes.get(at).map(|(parent, _)| *parent))
        .take_while(|at| *at > 1)
        .take(32)
        .any(|at| {
            let line = vendetta_protocol_rt::process::command_line(at).unwrap_or_default();
            processes.get(&at).is_some_and(|(_, name)| {
                detect::shared_server(name, &line).is_some() && detect::kept(name, at).is_none()
            })
        })
}

fn is_agent(provider: &str, pid: u32, name: &str) -> bool {
    let line = vendetta_protocol_rt::process::command_line(pid).unwrap_or_default();
    crate::agents::harness::detect::agent(name, &line, pid)
        .is_some_and(|harness| harness.id().as_str() == provider)
}

impl ResumeGuard {
    fn acquire<H: Terminal + ?Sized>(host: &H, provider: &str, session: &str) -> Result<Self> {
        let guard = Self::first(host, provider, session)?;
        // After the terminals answered: what they were asked before is done.
        guard.settled(provider)?;
        Ok(guard)
    }

    /// For a launch that gives the conversation its id. The agent it starts carries that as its
    /// chat's, so one an unknown launch left is found by it, and none found means none runs.
    fn first<H: Terminal + ?Sized>(host: &H, provider: &str, session: &str) -> Result<Self> {
        ensure!(safe_session_id(session), "Missing safe resume conversation");
        // A conversation runs once, wherever it is shown.
        let mut guard = Self::lock(&resume_store()?, &launch_key(&[provider, session]))?;
        guard.session = session.into();
        let mut panes = host.panes()?;
        let unplaced = crate::agents::discovery::Monitor::default().refresh(&mut panes);
        let agents = || {
            let placed = panes.iter().flat_map(|pane| &pane.agents);
            placed.chain(unplaced.iter().map(|found| &found.agent))
        };
        ensure!(
            !agents().any(|agent| agent.provider == provider
                && (agent.session_id == session
                    || agent.session_id.is_empty() && carries(agent.pid, session))),
            "Conversation is already running"
        );
        let servers = panes
            .iter()
            .filter_map(|pane| crate::agents::history::server_parts(&pane.server));
        guard.known = Known {
            servers: servers.map(|(_, pid, ..)| pid).collect(),
            others: agents()
                .filter(|agent| !agent.session_id.is_empty())
                .map(|agent| agent.pid)
                .collect(),
        };
        // One without a terminal is listed with no conversation while it has no keeper.
        ensure!(
            !vendetta_harness::native::Kept::all()
                .iter()
                .any(|(_, kept)| {
                    kept.provider == provider && kept.session == session && kept.runs()
                }),
            "Conversation is already running"
        );
        Ok(guard)
    }

    /// Refuses while the launch before this one is live or uncertain. One whose process went on
    /// to another conversation is over.
    fn settled(&self, provider: &str) -> Result<()> {
        let Some(intent) = read_private_json::<ResumeIntent>(&self.path)? else {
            return Ok(());
        };
        match (&intent.receipt, &intent.claim) {
            (Some(receipt), _) if receipt.exited() || went_on(receipt, provider, &self.session) => {
                Ok(())
            }
            (None, Some(claim)) => claim.over(provider, &self.known),
            _ => bail!("Conversation launch is live or uncertain; refusing duplicate resume"),
        }
    }

    fn lock(dir: &Path, key: &str) -> Result<Self> {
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
        Ok(Self {
            _lock: lock,
            path: dir.join(format!("{key}.json")),
            session: String::new(),
            mark: vendetta_protocol_rt::process::uuid()?,
            claimed: false.into(),
            known: Known::default(),
        })
    }

    /// Fences the conversation until its launch is known, and gives what [`Self::unclaim`] takes.
    fn claim(&self) -> Result<Option<ResumeIntent>> {
        let before = read_private_json(&self.path)?;
        let claim = Claim {
            boot: vendetta_protocol_rt::process::boot_id().to_owned(),
            at_ms: vendetta_protocol::now_ms_i64(),
            mark: self.mark.clone(),
        };
        save_launch_value(
            &self.path,
            &ResumeIntent {
                receipt: None,
                claim: Some(claim),
            },
        )?;
        self.claimed.set(true);
        Ok(before)
    }

    /// Nothing was started: as it was `before` the claim.
    fn unclaim(&self, before: Option<ResumeIntent>) -> Result<()> {
        self.claimed.set(false);
        match before {
            Some(before) => save_launch_value(&self.path, &before),
            None => Ok(fs::remove_file(&self.path)?),
        }
    }

    fn record<H: Terminal + ?Sized>(&self, host: &H, receipt: &LaunchReceipt) -> Result<()> {
        let receipt = host.launched(receipt)?;
        save_launch_value(
            &self.path,
            &ResumeIntent {
                receipt: Some(receipt),
                claim: None,
            },
        )
    }
}

/// Whether the process `started` for the conversation `session` runs another one by now, as after
/// `/clear`.
fn went_on(started: &crate::agents::master_start::Receipt, provider: &str, session: &str) -> bool {
    let process = vendetta_protocol::process_key(
        vendetta_protocol_rt::process::boot_id(),
        provider,
        started.pane_pid,
        &started.pane_start,
    );
    let own = vendetta_protocol::conversation_key("", provider, 0, "", session);
    crate::agents::history::last_conversation(&process).is_some_and(|last| last != own)
}

/// What the last start of the conversation `session` began, where that is known.
pub fn last_start(provider: &str, session: &str) -> Option<crate::agents::master_start::Receipt> {
    let key = launch_key(&[provider, session]);
    let path = resume_store().ok()?.join(format!("{key}.json"));
    read_private_json::<ResumeIntent>(&path).ok()??.receipt
}

/// Whether process `pid` was started for the chat `id`.
fn carries(pid: u32, id: &str) -> bool {
    let start = crate::agents::discovery::process_start(pid);
    let carried = crate::agents::session_profiles::carried(pid, &start);
    carried.is_some_and(|carried| carried.chat.as_deref() == Some(id))
}

/// A launch for a chat whose harness takes its conversation's id: the chat's id is that, so the
/// conversation is known before anything runs, and is one however often it is started.
struct Named {
    guard: ResumeGuard,
    arguments: Vec<String>,
    /// Where it began, when an earlier start of it did.
    cwd: Option<String>,
}

impl Named {
    fn of<H: Terminal + ?Sized>(host: &H, provider: &str) -> Result<Option<Self>> {
        let Some(id) = crate::agents::session_profiles::started_for()
            .filter(|_| crate::agents::harness::capabilities(provider).session_at_launch)
        else {
            return Ok(None);
        };
        let guard = ResumeGuard::first(host, provider, &id)?;
        let begun = crate::agents::harness::sessions::locate(provider, &id, None)?;
        let (arguments, cwd) = match begun {
            Some(begun) => {
                let file = begun.path.to_str().context("Non-UTF8 session file")?;
                let resume = crate::agents::harnesses::resume(provider, &id, file, &begun.cwd)?;
                (resume, Some(begun.cwd))
            }
            None => (
                crate::agents::harnesses::session_arguments(provider, &id)?,
                None,
            ),
        };
        Ok(Some(Self {
            guard,
            arguments,
            cwd,
        }))
    }
}

struct RememberLaunch<'a> {
    provider: &'a str,
    cwd: &'a str,
    destination: LaunchDestination<'a>,
    command: &'a [&'a str],
    /// Where in `command` the launch's own arguments are, which a resume
    /// repeats: after the configured ones, before what is this start's alone.
    own: std::ops::Range<usize>,
    resume: Option<&'a ResumeGuard>,
    saved: Option<&'a SavedLaunch>,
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
        own,
        resume,
        saved,
    } = launch;
    crate::agents::above::above().launch_ready(provider)?;
    // The logins a resume took before, else this launch's.
    let taken = match saved {
        Some(saved) => crate::agents::logins::overlay(provider, &saved.logins, saved.login),
        None => crate::agents::logins::current(provider),
    };
    let picked = saved.is_some_and(|saved| saved.picked);
    let logins = &taken.logins;
    // The coordinator's proxies, as they are now: never kept with the launch.
    let mut environment = crate::agents::above::above().launch_environment(provider, logins);
    environment.extend(crate::agents::logins::pick_marker(&taken));
    environment.extend(crate::agents::session_profiles::chat_marker());
    environment.extend(resume.map(|guard| format!("{START}={}", guard.mark)));
    let shared = crate::agents::above::above().launch_arguments(provider, logins);
    let mut launched = crate::agents::launch::launch_command(&environment, command);
    launched.extend(shared.iter().map(String::as_str));
    let receipt = command_with_resume(host, cwd, destination, &launched, resume)?;
    let root = host.launched(&receipt)?;
    let saved = SavedLaunch {
        provider: provider.into(),
        cwd: cwd.into(),
        own: Some(
            command[own.clone()]
                .iter()
                .map(|value| (*value).into())
                .collect(),
        ),
        command: command[..own.end]
            .iter()
            .map(|value| (*value).into())
            .collect(),
        session: None,
        resumed: resume.map(|guard| guard.session.clone()),
        launched_by: None,
        scheduled_by: None,
        logins: crate::agents::logins::wire(logins),
        login: taken.pick(),
        picked,
        headless: host.headless(),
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
    saved.follow(&entry.provider, &entry.session_id)?;
    saved.validate(entry)?;
    let profile = saved.validate_profile(crate::agents::session_profiles::restore(entry)?)?;
    // What the resume runs must start here now, before anything is stopped.
    saved.repeated(&profile)?;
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

/// Whether the conversation `session` ran without a terminal when it was started last, by Vendetta
/// or by hand, or was to change since: that start alone says it, whatever ran before.
pub fn ran_headless(provider: &str, session: &str) -> bool {
    use crate::agents::history;
    let key = vendetta_protocol::conversation_key("", provider, 0, "", session);
    let runs = history::recorded(&key).into_iter();
    let newest = runs.max_by_key(|entry| entry.updated_ms);
    // One started a moment ago is in no record yet.
    let since = last_start(provider, session).filter(|last| {
        newest.as_ref().is_none_or(|entry| {
            history::server_parts(&last.server)
                .and_then(|(_, _, _, boot)| history::started_ms(boot?, &last.pane_start))
                .is_some_and(|start| start > entry.updated_ms)
        })
    });
    if let Some(last) = since {
        return comes_back_headless(&last.server, last.pane_pid, &last.pane_start);
    }
    if let Some(entry) = newest {
        return is_headless(&entry);
    }
    conversation_launch_path(provider, session)
        .and_then(|path| read_private_json::<SavedLaunch>(&path))
        .is_ok_and(|saved| saved.is_some_and(|saved| saved.headless))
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

/// Starts the conversation of `entry` again. Whatever fails before its launch is made is
/// [`NothingStarted`].
pub fn restore<H: Terminal + ?Sized>(
    host: &H,
    entry: &crate::agents::history::Entry,
) -> Result<LaunchReceipt> {
    let mut guard = None;
    restore_guarded(host, entry, &mut guard).map_err(|error| {
        let claimed = guard.is_some_and(|guard| guard.claimed.get());
        match claimed || error.is::<NothingStarted>() {
            true => error,
            false => NothingStarted(format!("{error:#}")).into(),
        }
    })
}

fn restore_guarded<H: Terminal + ?Sized>(
    host: &H,
    entry: &crate::agents::history::Entry,
    guard: &mut Option<ResumeGuard>,
) -> Result<LaunchReceipt> {
    let mut entry = entry.clone();
    crate::agents::harness::recover_metadata(&mut entry)?;
    let server = host.server_key()?;
    ensure!(
        !server.is_empty()
            && (entry.server.is_empty()
                // It changed between a terminal and none.
                || host.headless() != runs_headless(&entry.server)
                || crate::agents::history::server_namespace(&server)
                    == crate::agents::history::server_namespace(&entry.server)),
        "This history belongs to a different tmux socket"
    );
    let guard = &*guard.insert(ResumeGuard::acquire(
        host,
        &entry.provider,
        &entry.session_id,
    )?);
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
    let headless_workflows = host
        .headless()
        .then(|| crate::agents::above::above().headless_instructions(&entry.project, &conversation))
        .flatten();
    // First: for a folder that is gone it says how to go on in another.
    let resume = resume_arguments(&entry)?;
    let saved = read_private_json::<SavedLaunch>(&process_launch_path(
        &entry.server,
        entry.pid,
        &entry.process_start,
    )?)?;
    if let Some(settings) = masters(host, &entry)? {
        if let Some(saved) = &saved {
            saved.validate(&entry)?;
        }
        let held = crate::agents::master_start::Guard::wait(
            host.socket(),
            &entry.project,
            crate::agents::master_start::START_WAIT,
        )?;
        let receipt = master(
            host,
            MasterLaunch {
                held: Some(&held),
                settings: &settings,
                provider: &entry.provider,
                cwd: &entry.cwd,
                destination: LaunchDestination::New {
                    name: &entry.project,
                },
                file: Some(Path::new(&entry.session_file)),
                resume: Some(guard),
                saved,
            },
        )?;
        guard.record(host, &receipt)?;
        return Ok(receipt);
    }
    if let Some(mut saved) = saved {
        saved.follow(&entry.provider, &entry.session_id)?;
        let profile = saved.validate_profile(crate::agents::session_profiles::restore(&entry)?)?;
        saved.validate(&entry)?;
        let (repeated, configured) = saved.repeated(&profile)?;
        let mut command: Vec<_> = repeated.iter().map(String::as_str).collect();
        let own = configured..command.len();
        command.extend_from_slice(&instructions);
        command.extend(resume.iter().map(String::as_str));
        validate_launch(&saved.cwd, &command)?;
        let receipt = crate::terminals::headless::with_instructions(headless_workflows, || {
            remember_launch(
                host,
                RememberLaunch {
                    provider: &entry.provider,
                    cwd: &saved.cwd,
                    destination: LaunchDestination::New {
                        name: &entry.project,
                    },
                    command: &command,
                    own,
                    resume: Some(guard),
                    saved: Some(&saved),
                },
            )
        })?;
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
    let provider = vendetta_base::harnesses::id_of(&entry.provider)
        .with_context(|| format!("Cannot restore unknown provider: {}", entry.provider))?;
    let program = crate::agents::harnesses::program(provider, Path::new(&entry.cwd))?;
    let profile = crate::agents::session_profiles::restore(&entry)?;
    let profile_arguments = profile
        .as_ref()
        .map(|(_, profile)| crate::agents::session_profiles::arguments(profile))
        .transpose()?
        .unwrap_or_default();
    let policy =
        crate::agents::harnesses::policy(provider)?.beside(provider, &profile_arguments)?;
    let profile_environment = profile
        .as_ref()
        .map(|(token, _)| format!("{}={token}", crate::agents::session_profiles::MARKER));
    let mut command = Vec::new();
    policy.append_command(&mut command, &program, profile_environment.as_deref());
    let configured = command.len();
    command.extend(profile_arguments.iter().map(String::as_str));
    let own = configured..command.len();
    command.extend_from_slice(&instructions);
    command.extend(resume.iter().map(String::as_str));
    let receipt = crate::terminals::headless::with_instructions(headless_workflows, || {
        remember_launch(
            host,
            RememberLaunch {
                provider: &entry.provider,
                cwd: &entry.cwd,
                destination: LaunchDestination::New {
                    name: &entry.project,
                },
                command: &command,
                own,
                resume: Some(guard),
                saved: None,
            },
        )
    })?;
    guard.record(host, &receipt)?;
    if let Some((_, digest)) = &carried {
        crate::agents::above::above().carried(&conversation, digest);
    }
    Ok(receipt)
}

/// `[master.start]`, where the conversation of `entry` is the Master's and that starts it again.
fn masters<H: Terminal + ?Sized>(
    host: &H,
    entry: &crate::agents::history::Entry,
) -> Result<Option<crate::agents::master_start::Settings>> {
    use crate::agents::master_start;
    if host.headless()
        || !master_start::is_master(
            master_start::project(host.socket())?,
            &entry.project,
            &entry.cwd,
        )
    {
        return Ok(None);
    }
    let settings = master_start::start()?;
    Ok(master_start::resumes(&settings, &entry.provider)?.then_some(settings))
}

/// A start of the Master, whose own launcher gives it its instructions.
struct MasterLaunch<'a> {
    /// The single-launch fence, where the caller holds it.
    held: Option<&'a crate::agents::master_start::Guard>,
    settings: &'a crate::agents::master_start::Settings,
    provider: &'a str,
    cwd: &'a str,
    destination: LaunchDestination<'a>,
    /// The transcript it goes on with.
    file: Option<&'a Path>,
    resume: Option<&'a ResumeGuard>,
    /// What that conversation was started with.
    saved: Option<SavedLaunch>,
}

fn master<H: Terminal + ?Sized>(host: &H, launch: MasterLaunch<'_>) -> Result<LaunchReceipt> {
    let MasterLaunch {
        held,
        settings,
        provider,
        cwd,
        destination,
        file,
        resume,
        saved,
    } = launch;
    let (own, picked) = saved.as_ref().map_or_else(Default::default, |saved| {
        (saved.own.clone().unwrap_or_default(), saved.picked)
    });
    let taken = match &saved {
        Some(saved) => crate::agents::logins::overlay(provider, &saved.logins, saved.login),
        None => crate::agents::logins::current(provider),
    };
    let mut command: Vec<String> = resume
        .map(|guard| format!("{START}={}", guard.mark))
        .into_iter()
        .collect();
    command.extend(crate::agents::master_start::command(
        settings,
        Path::new(cwd),
        file,
        &taken,
        &own,
    )?);
    let command: Vec<&str> = command.iter().map(String::as_str).collect();
    let receipt = match held {
        Some(held) => {
            let project = host.launch_project(&destination)?;
            master_command_with_resume(host, held, &project, cwd, destination, &command, resume)?
        }
        None => command_with_resume(host, cwd, destination, &command, resume)?,
    };
    // The owner's command signs in as it does: nothing of it is kept.
    if crate::agents::master_start::harness(settings)?.is_none() {
        return Ok(receipt);
    }
    let root = host.launched(&receipt)?;
    let saved = SavedLaunch {
        provider: provider.into(),
        cwd: cwd.into(),
        command: crate::agents::harnesses::program(provider, Path::new(cwd))?,
        own: Some(own),
        session: None,
        resumed: resume.map(|guard| guard.session.clone()),
        launched_by: None,
        scheduled_by: None,
        logins: crate::agents::logins::wire(&taken.logins),
        login: taken.pick(),
        picked,
        headless: false,
    };
    save_launch_value(
        &process_launch_path(&root.server, root.pane_pid, &root.pane_start)?,
        &saved,
    )?;
    Ok(receipt)
}

/// Starts the Master in its folder, on a new conversation and the logins
/// [`logins::current`](crate::agents::logins::current) says.
pub fn fresh_master<H: Terminal + ?Sized>(
    host: &H,
    held: &crate::agents::master_start::Guard,
    settings: &crate::agents::master_start::Settings,
    cwd: &str,
    destination: LaunchDestination<'_>,
) -> Result<LaunchReceipt> {
    let harness = crate::agents::master_start::harness(settings)?;
    master(
        host,
        MasterLaunch {
            held: Some(held),
            settings,
            provider: harness.as_deref().unwrap_or_default(),
            cwd,
            destination,
            file: None,
            resume: None,
            saved: None,
        },
    )
}

/// Resumes the Master's conversation `session`, whose transcript is `file`,
/// for a schedule, as it was started last.
pub fn scheduled_master<H: Terminal + ?Sized>(
    host: &H,
    settings: &crate::agents::master_start::Settings,
    provider: &str,
    cwd: &str,
    destination: LaunchDestination<'_>,
    session: &str,
    file: &Path,
) -> Result<LaunchReceipt> {
    let saved = read_private_json(&conversation_launch_path(provider, session)?)?;
    master(
        host,
        MasterLaunch {
            held: None,
            settings,
            provider,
            cwd,
            destination,
            file: Some(file),
            resume: None,
            saved,
        },
    )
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
    // Refused, nothing was launched: what runs the conversation may be listed soon.
    let guard = session_id
        .map(|id| ResumeGuard::acquire(host, provider, id))
        .transpose()
        .map_err(vendetta_scheduler::not_yet)?;
    let destination = LaunchDestination::New { name: session };
    if let Some(id) = session_id
        && let Some(mut saved) =
            read_private_json::<SavedLaunch>(&conversation_launch_path(provider, id)?)?
    {
        saved.follow(provider, id)?;
        ensure!(
            provider == saved.provider && saved.session.as_deref() == Some(id) && saved.cwd == cwd,
            "Scheduled resume differs from original launch"
        );
        let profile =
            saved.validate_profile(crate::agents::session_profiles::lookup(provider, id, None)?)?;
        let (repeated, configured) = saved.repeated(&profile)?;
        let mut command: Vec<_> = repeated.iter().map(String::as_str).collect();
        let own = configured..command.len();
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
                own,
                resume: Some(guard),
                saved: Some(&saved),
            },
        )?;
        guard.record(host, &receipt)?;
        return Ok(receipt);
    }
    let profile = session_id
        .map(|id| crate::agents::session_profiles::lookup(provider, id, None))
        .transpose()?
        .flatten();
    let program = crate::agents::harnesses::program(provider, Path::new(cwd))?;
    let environment = profile
        .as_ref()
        .map(|(token, _)| format!("{}={token}", crate::agents::session_profiles::MARKER));
    let profile_arguments = profile
        .as_ref()
        .map(|(_, profile)| crate::agents::session_profiles::arguments(profile))
        .transpose()?
        .unwrap_or_default();
    let policy =
        crate::agents::harnesses::policy(provider)?.beside(provider, &profile_arguments)?;
    let mut command = Vec::with_capacity(
        4 + policy.environment.len()
            + policy.arguments.len()
            + profile_arguments.len()
            + arguments.len(),
    );
    policy.append_command(&mut command, &program, environment.as_deref());
    let configured = command.len();
    command.extend(profile_arguments.iter().map(String::as_str));
    let own = configured..command.len();
    command.extend_from_slice(arguments);
    validate_launch(cwd, &command)?;
    let receipt = remember_launch(
        host,
        RememberLaunch {
            provider,
            cwd,
            destination,
            command: &command,
            own,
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
    let program = crate::agents::harnesses::program(provider, Path::new(cwd))?;
    let chosen = crate::agents::harnesses::arguments(provider, choice)?;
    let policy = crate::agents::harnesses::policy(provider)?.beside(provider, &chosen)?;
    let mut command = Vec::new();
    policy.append_command(&mut command, &program, None);
    let configured = command.len();
    command.extend(chosen.iter().map(String::as_str));
    let own = configured..command.len();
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
            own,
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
    let named = Named::of(host, provider)?;
    let begun = named.as_ref().and_then(|named| named.cwd.as_deref());
    let cwd = begun.unwrap_or(cwd);
    let program = crate::agents::harnesses::program(provider, Path::new(cwd))?;
    let chosen = crate::agents::harnesses::arguments(provider, choice)?;
    let policy = crate::agents::harnesses::policy(provider)?.beside(provider, &chosen)?;
    let mut command = Vec::with_capacity(
        5 + policy.environment.len() + policy.arguments.len() + chosen.len() + arguments.len(),
    );
    policy.append_command(&mut command, &program, None);
    let configured = command.len();
    command.extend(chosen.iter().map(String::as_str));
    let own = configured..command.len();
    command.extend_from_slice(arguments);
    remember_named(
        host,
        named.as_ref(),
        RememberLaunch {
            provider,
            cwd,
            destination,
            command: &command,
            own,
            resume: None,
            saved: None,
        },
    )
}

/// [`remember_launch`] with the conversation's id, where the harness takes it.
fn remember_named<'a, H: Terminal + ?Sized>(
    host: &H,
    named: Option<&'a Named>,
    launch: RememberLaunch<'a>,
) -> Result<LaunchReceipt> {
    let Some(named) = named else {
        return remember_launch(host, launch);
    };
    let mut command = launch.command.to_vec();
    command.extend(named.arguments.iter().map(String::as_str));
    let receipt = remember_launch(
        host,
        RememberLaunch {
            command: &command,
            resume: Some(&named.guard),
            ..launch
        },
    )?;
    named.guard.record(host, &receipt)?;
    Ok(receipt)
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
    let named = Named::of(host, provider)?;
    let begun = named.as_ref().and_then(|named| named.cwd.as_deref());
    let cwd = begun.unwrap_or(cwd);
    let chosen = crate::agents::harnesses::arguments(provider, choice)?;
    let arguments = crate::agents::session_profiles::arguments(profile)?;
    let own = [&chosen[..], &arguments[..]].concat();
    let policy = crate::agents::harnesses::policy(provider)?.beside(provider, &own)?;
    let program = crate::agents::harnesses::program(provider, Path::new(cwd))?;
    // Persist before any launch side effect. A lost receipt must never erase
    // the launch contract; the inherited marker is recorded by lifecycle discovery.
    let token = crate::agents::session_profiles::prepare(profile)?;
    let environment = format!("{}={token}", crate::agents::session_profiles::MARKER);
    let mut command = Vec::with_capacity(
        4 + policy.environment.len() + policy.arguments.len() + own.len() + extra.len(),
    );
    policy.append_command(&mut command, &program, Some(&environment));
    let configured = command.len();
    // The profile's arguments end the restored command, which checks them.
    command.extend(own.iter().map(String::as_str));
    let own = configured..command.len();
    command.extend_from_slice(extra);
    let mut receipt = remember_named(
        host,
        named.as_ref(),
        RememberLaunch {
            provider,
            cwd,
            destination,
            command: &command,
            own,
            resume: None,
            saved: None,
        },
    )?;
    receipt.launch_token = Some(token);
    Ok(receipt)
}

/// Launch argv directly, sharing the exact placement and background semantics
/// of provider launches. The env prefix guarantees tmux never uses a shell.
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
    place(host, cwd, destination, command, resume)
}

/// A launch into the Master's folder in its project is the Master's, under
/// its single-launch fence; any other in Chats is an ordinary chat. Refused,
/// nothing was launched: the start that holds the fence may settle soon.
fn master_guard<H: Terminal + ?Sized>(
    host: &H,
    project: &str,
    cwd: &str,
) -> Result<Option<crate::agents::master_start::Guard>> {
    let master = crate::agents::master_start::project(host.socket())?;
    if crate::agents::master_start::is_master(master, project, cwd) {
        crate::agents::master_start::Guard::acquire(host.socket(), project)
            .map(Some)
            .map_err(vendetta_scheduler::not_yet)
    } else {
        Ok(None)
    }
}

/// Caller already holds the shared durable lock.
#[cfg(test)]
pub(super) fn master_command<H: Terminal + ?Sized>(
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
    // As in `master_guard`: up to here nothing was launched.
    ensure_master_absent(host, project)
        .and_then(|()| guard.claim(project))
        .map_err(vendetta_scheduler::not_yet)?;
    let receipt = place(host, cwd, destination, command, resume).inspect_err(|error| {
        if error.is::<NothingStarted>() {
            let _ = guard.unclaim();
        }
    })?;
    let master = host.launched(&receipt)?;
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

/// Refuses, before the Master's agent `pid` is stopped, a start that what else runs in its
/// folder would refuse once it is gone.
pub fn check_master_alone<H: Terminal + ?Sized>(host: &H, project: &str, pid: u32) -> Result<()> {
    let mut panes = host.panes()?;
    crate::agents::discovery::Monitor::default().refresh(&mut panes);
    let mut processes = crate::agents::discovery::processes();
    without_agent(&mut panes, &mut processes, pid);
    ensure_master_panes_absent(project, panes.iter(), &processes)
}

/// `panes` and `processes` as they are once agent `pid` ended: its pane goes with it where
/// Vendetta launched it or it is the pane's root, else its shell stays.
fn without_agent(
    panes: &mut Vec<Pane>,
    processes: &mut std::collections::HashMap<u32, (u32, String)>,
    pid: u32,
) {
    panes.retain_mut(|pane| {
        let agents = pane.agents.len();
        pane.agents.retain(|agent| agent.pid != pid);
        pane.agents.len() == agents || pane.managed_project.is_none() && pane.pid != pid
    });
    let mut next = pid;
    while !panes.iter().any(|pane| pane.pid == next)
        && let Some((parent, _)) = processes.remove(&next)
    {
        next = parent;
    }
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

/// A launch that surely started nothing, and why, as the owner reads it.
#[derive(Debug)]
pub struct NothingStarted(pub String);

impl std::fmt::Display for NothingStarted {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{}. Nothing was started.",
            self.0.trim_end_matches('.')
        )
    }
}

impl std::error::Error for NothingStarted {}

/// Place a checked launch, its harness readying the workspace first:
/// Vendetta launches are explicit, so a new project does not stop at a
/// harness's trust dialog.
fn place<H: Terminal + ?Sized>(
    host: &H,
    cwd: &str,
    destination: LaunchDestination<'_>,
    command: &[&str],
    resume: Option<&ResumeGuard>,
) -> Result<LaunchReceipt> {
    if let Some(provider) = launches(command) {
        crate::agents::harnesses::prepare(&provider, cwd)?;
    }
    let before = resume.map(ResumeGuard::claim).transpose()?;
    let placed = host.place(cwd, destination, command);
    if let (Err(error), Some(resume), Some(before)) = (&placed, resume, before)
        && error.is::<NothingStarted>()
    {
        resume.unclaim(before)?;
    }
    placed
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
