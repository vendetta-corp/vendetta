//! What a harness needs to keep a session: the native record and private socket the worker reads
//! ([`host`]), and the keeper of a program that runs without a terminal ([`keep`]). What differs
//! from harness to harness is asked of it through [`host::Harness`], [`keep::Speaker`] and
//! [`keep::Launch`]. Sensitive snapshots and commands never leave memory.

mod adopt;
pub mod again;
pub mod asks;
pub mod forms;
pub mod given;
pub mod host;
pub mod keep;
pub mod pipes;
pub mod reads;
mod start;
pub mod transport;
pub mod wire;

use anyhow::{Context, Result, ensure};
use std::{
    fs,
    io::{Read, Write},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        net::UnixStream,
    },
    path::{Component, Path, PathBuf},
    time::Duration,
};
use vendetta_harness::native::{Known, NativeRecord, earlier_records};
use vendetta_harness::status::{Background, BackgroundKind};
use vendetta_protocol::State;

/// How long what was last heard of a session stands.
pub const FRESH: Duration = Duration::from_secs(5);
/// How often a record whose state stands is written again for its heartbeat:
/// each write wakes the worker. Well inside the worker's own 5 s freshness
/// (`crates/agents/src/agents/native.rs`): at 5 s, a record went stale for a
/// moment before each beat, and its chat flipped stale and back.
pub const BEAT: Duration = Duration::from_secs(2);
pub const EXTERNAL_LIMIT: usize = 128 * 1024;
/// What the open approvals an inspection names take of that together.
pub const MAX_APPROVALS_BYTES: usize = 96 * 1024;
/// A command list is larger than any other reply.
pub const COMMANDS_LIMIT: usize = 512 * 1024;
pub const IO_TIME: Duration = Duration::from_millis(250);
/// Prompt fates the helper keeps for the worker.
pub const MAX_FATES: usize = 64;

pub fn uid() -> u32 {
    vendetta_protocol_rt::process::uid()
}

pub fn parent(pid: u32) -> Result<u32> {
    vendetta_protocol_rt::process::info(pid)
        .map(|(parent, _)| parent)
        .context("Missing process parent")
}

/// What a record last said, and when that last changed.
#[derive(Clone)]
pub struct Observed {
    pub state: State,
    pub question: bool,
    pub session: String,
    /// The id of the dialog open in the program's terminal; `None` when unknown,
    /// as an earlier helper's record does not say.
    pub dialog: Option<Option<String>>,
    /// The open approvals' ids; `None` when unknown, as `dialog`.
    pub approvals: Option<Vec<String>>,
    /// When the newest of them opened.
    pub approval_ms: Option<i64>,
    /// The turn it was in, where the harness named one.
    pub turn: Option<String>,
    /// The permission mode last reported, kept while a snapshot omits it.
    pub permission_mode: Option<String>,
    /// When the model or effort last changed.
    pub choice_ms: Option<i64>,
    /// When the compaction it was in began.
    pub compacting_ms: Option<i64>,
    /// The conversation's display name last reported in the record.
    pub title: Option<String>,
    /// When the helper that said so was last there.
    pub heard: i64,
    pub at: i64,
}

/// The last known state, its question, session, and time an earlier helper of
/// this root recorded: a new helper is no activity.
pub fn carried(
    records: &[(PathBuf, bool)],
    provider: &str,
    root: u32,
    start: &str,
) -> Option<Observed> {
    records
        .iter()
        .filter_map(|(path, _)| {
            let meta = fs::symlink_metadata(path).ok()?;
            if !meta.is_file() || meta.len() > 64 * 1024 {
                return None;
            }
            let record: NativeRecord = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
            let hook = &record.hook;
            if hook.provider != provider || hook.pid != root || hook.process_start != start {
                return None;
            }
            Some(record)
        })
        .max_by_key(|record| record.hook.heartbeat_ms)
        .and_then(|record| {
            let known = match record.hook.state {
                State::Unknown => record.known?,
                state => Known {
                    state,
                    question: record.hook.question_pending.unwrap_or(false),
                },
            };
            Some(Observed {
                state: known.state,
                question: known.question,
                session: record.hook.session_id,
                dialog: None,
                approvals: None,
                approval_ms: record.hook.approval_ms,
                turn: record.hook.turn.clone(),
                permission_mode: record.hook.permission_mode.clone(),
                choice_ms: record.hook.choice_ms,
                compacting_ms: record.hook.compacting_ms,
                title: record.hook.title.clone(),
                heard: record.hook.heartbeat_ms,
                at: record.hook.updated_ms,
            })
        })
}

/// The work of `background` that only the harness can name: the helper finds the
/// shells itself.
pub fn without_shells(background: &[Background]) -> Vec<Background> {
    background
        .iter()
        .filter(|work| work.kind != BackgroundKind::Shell)
        .cloned()
        .collect()
}

/// The session the root's newest earlier helper served, and the work other than
/// shells it last named there.
pub fn working(
    records: &[(PathBuf, bool)],
    provider: &str,
    root: u32,
    start: &str,
) -> (String, Vec<Background>) {
    records
        .iter()
        .filter_map(|(path, _)| NativeRecord::read(path))
        .map(|record| record.hook)
        .filter(|hook| hook.provider == provider && hook.pid == root && hook.process_start == start)
        .max_by_key(|hook| hook.heartbeat_ms)
        .map(|hook| (hook.session_id, without_shells(&hook.background)))
        .unwrap_or_default()
}

/// The first session of the root, as its earlier helpers' `records` have it.
pub fn first_session(
    records: &[(PathBuf, bool)],
    provider: &str,
    root: u32,
    start: &str,
) -> Option<String> {
    records
        .iter()
        .filter_map(|(path, _)| NativeRecord::read(path))
        .filter(|record| {
            let hook = &record.hook;
            hook.provider == provider && hook.pid == root && hook.process_start == start
        })
        .min_by_key(|record| record.hook.heartbeat_ms)
        .map(|record| record.first_session)
        .filter(|session| !session.is_empty())
}

/// The records earlier helpers of the root left in `records`.
pub fn earlier(
    records: &Path,
    provider: &str,
    root: u32,
    start: &str,
    own: &Path,
) -> Vec<(PathBuf, bool)> {
    earlier_records(records, provider, root, start, own)
}

pub fn prune(records: &[(PathBuf, bool)]) {
    for (path, gone) in records {
        if *gone {
            let _ = fs::remove_file(path);
        }
    }
}

pub fn peer(stream: &UnixStream) -> Result<(u32, u32)> {
    vendetta_protocol_rt::process::peer(stream).context("Missing peer identity")
}

pub fn valid_session(session: &str) -> bool {
    !session.is_empty() && session.len() <= 4096 && !session.chars().any(char::is_control)
}

/// Writes `bytes` to the record at `path` whole, through a temporary of
/// this process's and this write's own (one a crash left never blocks it),
/// remade with its folder when that went; the record's metadata.
pub fn store(path: &Path, bytes: &[u8]) -> Result<fs::Metadata> {
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let temporary = path.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let open = || {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
    };
    let mut file = match open() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            private_dir(path.parent().context("Native record without a folder")?)?;
            open()?
        }
        opened => opened?,
    };
    let written = file
        .write_all(bytes)
        .and_then(|()| file.metadata())
        .and_then(|meta| fs::rename(&temporary, path).map(|()| meta));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    Ok(written?)
}

pub fn private_dir(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), "Private directory must be absolute");
    let mut current = PathBuf::new();
    for component in path.components() {
        ensure!(
            matches!(component, Component::RootDir | Component::Normal(_)),
            "Invalid private directory"
        );
        current.push(component);
        match fs::symlink_metadata(&current) {
            Ok(meta) => ensure!(
                meta.is_dir() && !meta.file_type().is_symlink(),
                "Unsafe directory component"
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::DirBuilder::new().mode(0o700).create(&current)?
            }
            Err(e) => return Err(e.into()),
        }
    }
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.uid() == uid() && meta.mode() & 0o777 == 0o700,
        "Directory must be owned mode 0700"
    );
    Ok(())
}

pub fn nonce() -> Result<String> {
    let mut bytes = [0u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut value = String::with_capacity(32);
    for byte in bytes {
        value.push(HEX[(byte >> 4) as usize] as char);
        value.push(HEX[(byte & 15) as usize] as char);
    }
    Ok(value)
}

/// The running vendetta binary, to notice an upgrade replacing it.
pub struct Executable {
    pub path: PathBuf,
    pub dev: u64,
    pub ino: u64,
}

impl Executable {
    pub fn current() -> std::io::Result<Self> {
        let path = std::env::current_exe()?;
        // Inspect the running inode, not a replacement racing startup at path.
        let metadata = vendetta_protocol_rt::process::program(std::process::id())
            .ok_or_else(|| std::io::Error::other("The running program is unknown"))?;
        Ok(Self {
            path,
            dev: metadata.dev(),
            ino: metadata.ino(),
        })
    }

    pub fn replaced(&self) -> bool {
        fs::metadata(&self.path).is_ok_and(|metadata| {
            metadata.is_file()
                && metadata.len() > 0
                && metadata.mode() & 0o111 != 0
                && (metadata.dev(), metadata.ino()) != (self.dev, self.ino)
        })
    }
}

#[cfg(test)]
mod tests;
