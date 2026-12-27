//! Private, at-most-once Master startup. This journal never contains user prompts.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
};

/// Loaded from the CLI-selected configuration before any managed workers or
/// controls are created, and again when the worker reloads it. Socket scope is
/// explicit: the Master is the Master only on its tmux server.
struct Configuration {
    socket: Option<PathBuf>,
    start: Option<Settings>,
}

impl Configuration {
    fn on_server(&self, socket: &Path) -> Result<bool> {
        Ok(self.start.is_some()
            && (self.socket.as_deref() == Some(socket)
                || self.socket.as_deref() == Some(absolute(socket)?.as_path())))
    }
}

vendetta_instance::instance_local! {
    static CONFIGURATION: vendetta_base::config::Live<Configuration> =
        vendetta_base::config::Live::new();
}

/// `socket` is the tmux server set in `[plugins.terminal-tmux]`; the agent in the
/// Master's folder is the Master only there.
pub fn configure(
    settings: &vendetta_protocol::Master,
    socket: Option<&Path>,
    path: Option<PathBuf>,
) -> Result<()> {
    let socket = socket.map(absolute).transpose()?;
    vendetta_base::config::set_running(path.as_deref().map(absolute).transpose()?);
    CONFIGURATION.set(Configuration {
        socket,
        start: settings.start.clone(),
    });
    Ok(())
}

/// Whether there is a Master, whatever the server: `[master.start]` is set.
pub fn on() -> bool {
    CONFIGURATION
        .get()
        .is_some_and(|config| config.start.is_some())
}

/// The project that holds the Master on this tmux server: Chats, when there
/// is a Master and this worker runs it. A worker joined to a coordinator that
/// chose another worker runs none, even while the coordinator is down.
pub fn project(socket: &Path) -> Result<Option<&'static str>> {
    Ok(configured(socket)?.filter(|_| vendetta_base::enrollment::runs_master()))
}

/// The project that would hold the Master on this tmux server had the
/// coordinator not chosen another worker: where a Master left from before
/// the move runs.
pub fn moved(socket: &Path) -> Result<Option<&'static str>> {
    Ok(configured(socket)?.filter(|_| !vendetta_base::enrollment::runs_master()))
}

fn configured(socket: &Path) -> Result<Option<&'static str>> {
    let Some(config) = CONFIGURATION.get() else {
        return Ok(None);
    };
    Ok(config
        .on_server(socket)?
        .then_some(vendetta_protocol::CHATS))
}

/// Why this worker starts no Master, when another runs it: `master_elsewhere`
/// with that worker's name, or `master_unknown` before the coordinator said.
pub fn elsewhere() -> Option<String> {
    use vendetta_base::enrollment::MasterPlace;
    match vendetta_base::enrollment::master_place() {
        MasterPlace::Alone | MasterPlace::Here => None,
        MasterPlace::Elsewhere(name) => Some(format!(
            "master_elsewhere: the Master runs on worker {name}, which starts it"
        )),
        MasterPlace::Unknown => Some(
            "master_unknown: this worker's coordinator has not named the worker that runs the Master"
                .into(),
        ),
    }
}

/// Whether an agent of `project` running in `cwd` is the Master, when
/// `master` is the project that holds it ([`project`]).
pub fn is_master(master: Option<&str>, project: &str, cwd: &str) -> bool {
    master == Some(project) && vendetta_protocol_rt::is_master_directory(cwd)
}

pub(super) use vendetta_protocol::MasterStart as Settings;

/// `[master.start]` as configured and valid, where the Master starts: a
/// person's starts in their Chats sandbox.
pub fn start() -> Result<Settings> {
    let start = CONFIGURATION
        .get()
        .context("Master configuration is not loaded")?
        .start
        .clone()
        .context("Configure master.start before starting the Master")?;
    start.validate()?;
    Ok(start)
}

/// What `start_master` launches: `[master.start]`, in the Master's folder,
/// which is made when missing.
pub fn settings() -> Result<(String, PathBuf, Settings)> {
    let start = start()?;
    let cwd = vendetta_protocol_rt::master_directory();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&cwd)
        .context("Create the Master's folder")?;
    ensure!(
        cwd.to_str()
            .is_some_and(|cwd| !cwd.chars().any(char::is_control)),
        "Invalid Master folder"
    );
    Ok((vendetta_protocol::CHATS.to_owned(), cwd, start))
}

/// What a host launches to start the Master in `cwd`, resuming `resume`
/// when set: `NAME=value` assignments, then the argv. The owner's `command`,
/// else the launcher of `settings.harness`, or the default harness, which
/// declares `master`.
pub fn command(settings: &Settings, cwd: &Path, resume: Option<&Path>) -> Result<Vec<String>> {
    if !settings.command.is_empty() {
        return from(settings, cwd, resume, None);
    }
    let harness = match settings.harness.clone() {
        Some(harness) => harness,
        None => crate::agents::harnesses::default_provider()?.to_string(),
    };
    let link = crate::agents::harness_link::held(&harness)?;
    ensure!(
        crate::agents::harness::capabilities(&harness).master,
        "{harness} runs no Master: set master.start.harness to one that does, or master.start.command"
    );
    let policy = crate::agents::harnesses::policy(&harness)?;
    from(settings, cwd, resume, Some((&harness, link.get(), &policy)))
}

/// [`command`] with its harness, when it has one, already found, and what
/// `[harnesses.ID]` gives each of its launches: `[master.start] arguments`
/// come after those, so they win where both name a flag.
fn from(
    settings: &Settings,
    cwd: &Path,
    resume: Option<&Path>,
    harness: Option<(
        &str,
        &dyn vendetta_harness::Harness,
        &crate::agents::harnesses::LaunchPolicy,
    )>,
) -> Result<Vec<String>> {
    let directory = cwd.to_str().context("Invalid Master cwd")?;
    let mut command = harness.map_or_else(Vec::new, |(_, _, policy)| policy.environment.clone());
    command.push(format!("VENDETTA_MASTER_CWD={directory}"));
    // Whatever its terminal carries: its own logins, as it reaches no proxy, or
    // in a sandbox those its image's proxy serves.
    command.extend(crate::agents::logins::own_markers(
        harness.map(|(id, _, _)| id),
    ));
    let Some((id, harness, policy)) = harness else {
        command.extend(settings.command.iter().cloned());
        if let Some(resume) = resume {
            let resume = resume.to_str().context("Non-UTF8 master session path")?;
            command.extend(["--resume".to_owned(), resume.to_owned()]);
        }
        return Ok(command);
    };
    // The program `[harnesses.ID] command` names, when it names one.
    let program = if crate::agents::harnesses::configured(id) {
        crate::agents::harnesses::program(id, cwd)?
    } else {
        Vec::new()
    };
    let given = harness.master_command(&vendetta_harness::wire::MasterRequest {
        cwd: cwd.to_owned(),
        arguments: [&policy.arguments[..], &settings.arguments[..]].concat(),
        resume: resume.map(Path::to_path_buf),
        program,
    })?;
    // A harness plugin is another program: what it answers is checked here too.
    given
        .check()
        .with_context(|| format!("{id} answered an invalid Master command"))?;
    command.extend(given.env);
    command.extend(given.argv);
    Ok(command)
}

/// Whether `start_master` can launch the Master: `[master.start]` is set.
pub fn startable() -> bool {
    on()
}

/// The lock file is permanent: unlinking it would split concurrent lock owners.
/// Unconfirmed intent survives errors and restarts. An exact live, ready receipt
/// or proof of its process exit can settle it; unknown outcomes fail closed.
pub struct Guard {
    dir: PathBuf,
    _lock: File,
}

impl Drop for Guard {
    fn drop(&mut self) {
        // Forked children can briefly retain the descriptor before exec.
        let _ = self._lock.unlock();
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub target: String,
    pub server: String,
    pub pane_pid: u32,
    pub pane_start: String,
}

impl Receipt {
    /// Whether `pid` is the very process that was started.
    pub fn is_process(&self, pid: u32) -> bool {
        self.pane_pid == pid && !self.exited()
    }

    pub fn exited(&self) -> bool {
        let Some((_, _, _, Some(boot))) = crate::agents::history::server_parts(&self.server) else {
            return false;
        };
        if boot.len() != 36
            || !boot.bytes().enumerate().all(|(index, byte)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    byte == b'-'
                } else {
                    byte.is_ascii_hexdigit()
                }
            })
        {
            return false;
        }
        let current = vendetta_protocol_rt::process::boot_id();
        if current.is_empty() {
            return false;
        }
        boot != current.trim()
            || crate::agents::history::process_exited(self.pane_pid, &self.pane_start)
    }
}

/// How long `start_master` waits for another holder of the launch lock,
/// such as this worker's scan confirming a Master it just started.
pub const START_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

impl Guard {
    pub fn acquire(socket: &Path, project: &str) -> Result<Self> {
        Self::at(Self::directory(socket, project)?)
    }

    /// [`Guard::acquire`], waiting up to `within` while another holds the
    /// lock: a start that then finds the Master answers it, and the intent
    /// file still keeps any launch from being replayed.
    pub fn wait(socket: &Path, project: &str, within: std::time::Duration) -> Result<Self> {
        Self::wait_at(Self::directory(socket, project)?, within)
    }

    fn wait_at(dir: PathBuf, within: std::time::Duration) -> Result<Self> {
        let deadline = std::time::Instant::now() + within;
        loop {
            match Self::at(dir.clone()) {
                Err(error) if Self::busy(&error) && std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                result => return result,
            }
        }
    }

    fn busy(error: &anyhow::Error) -> bool {
        error.chain().any(|cause| {
            cause
                .downcast_ref::<fs::TryLockError>()
                .is_some_and(|error| matches!(error, fs::TryLockError::WouldBlock))
        })
    }

    fn directory(socket: &Path, project: &str) -> Result<PathBuf> {
        let socket = absolute(socket)?;
        let root = crate::agents::hooks::directory().join("master-start");
        private_directory(&root)?;
        let mut digest = Sha256::new();
        digest.update(socket.as_os_str().as_bytes());
        digest.update([0]);
        digest.update(project.as_bytes());
        Ok(root.join(format!("{:x}", digest.finalize())))
    }

    fn at(dir: PathBuf) -> Result<Self> {
        private_directory(&dir)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(dir.join("launch.lock"))?;
        let meta = lock.metadata()?;
        ensure!(
            meta.is_file()
                && meta.uid() == vendetta_protocol_rt::process::uid()
                && meta.mode() & 0o077 == 0,
            "Master lock must be a private owned regular file"
        );
        lock.try_lock()
            .context("Master startup is already in progress; do not replay")?;
        let guard = Self { dir, _lock: lock };
        if let Some(receipt) = guard.receipt()?
            && receipt.exited()
        {
            guard.confirm(&receipt)?;
        }
        Ok(guard)
    }

    /// No launch receipt waits: [`Guard::confirm`] would change nothing.
    pub fn settled(&self) -> Result<bool> {
        Ok(self.receipt()?.is_none())
    }

    pub(super) fn pending(&self) -> Result<bool> {
        Ok(self.dir.join("intent.json").try_exists()?)
    }

    /// Must run under the lock, after final live-agent/session discovery and
    /// immediately before invoking tmux. Even a partial write consumes intent.
    pub(super) fn claim(&self, project: &str) -> Result<()> {
        ensure!(
            !self.dir.join("receipt.json").try_exists()?,
            "Unsettled Master launch receipt; manual recovery required"
        );
        let mut file = OpenOptions::new().write(true).create_new(true)
            .mode(0o600).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.dir.join("intent.json"))
            .context("Master startup was already attempted; inspect the Master and recover its launch intent manually")?;
        let result = (|| -> Result<()> {
            serde_json::to_writer(
                &mut file,
                &serde_json::json!({
                    "version": 1, "project": project, "status": "creation_uncertain"
                }),
            )?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            File::open(&self.dir)?.sync_all()?;
            Ok(())
        })();
        result.context("Cannot durably record Master intent; startup was not invoked")
    }

    pub(super) fn record(&self, receipt: &Receipt) -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.dir.join("receipt.json"))?;
        serde_json::to_writer(&mut file, receipt)?;
        file.sync_all()?;
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }

    fn receipt(&self) -> Result<Option<Receipt>> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.dir.join("receipt.json"))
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
                && meta.len() <= 64 * 1024,
            "Invalid Master launch receipt"
        );
        let mut raw = Vec::new();
        file.take(64 * 1024 + 1).read_to_end(&mut raw)?;
        Ok(Some(serde_json::from_slice(&raw)?))
    }

    pub fn confirm(&self, live: &Receipt) -> Result<()> {
        let Some(receipt) = self.receipt()? else {
            // A live Master remains usable, but cannot clear a no-target intent.
            return Ok(());
        };
        if receipt != *live {
            // An independently started/replaced live Master can accept new
            // owner input, but must never settle another startup's intent.
            return Ok(());
        }
        // Removing receipt first fails closed if interrupted during settlement.
        fs::remove_file(self.dir.join("receipt.json"))?;
        File::open(&self.dir)?.sync_all()?;
        match fs::remove_file(self.dir.join("intent.json")) {
            Ok(()) => {}
            // A recorded receipt without an intent must not strand startup.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}

fn private_directory(dir: &Path) -> Result<()> {
    vendetta_protocol_rt::private_directory(
        dir,
        "Master journal directory must be private, owned, and not a symlink",
    )
}

// Normalize existing ancestors too, so a missing socket has the same journal
// key after tmux starts, and equivalent paths share the cross-process guard.
fn absolute(path: &Path) -> Result<PathBuf> {
    let joined = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            other => {
                normalized.push(other.as_os_str());
                match fs::canonicalize(&normalized) {
                    Ok(path) => normalized = path,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
        }
    }
    Ok(normalized)
}

#[cfg(test)]
mod tests;
