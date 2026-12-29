//! The Claude Mod's helper (`vendetta-harness-claude bridge`), the Mod's
//! private transport to the worker. Sensitive snapshots and commands never
//! leave memory.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};
use vendetta_harness::native::{self, Known, NativeRecord, earlier_records};
use vendetta_harness::status::{Background, BackgroundKind};
use vendetta_protocol::State;
#[cfg(test)]
use {std::os::unix::fs::PermissionsExt, vendetta_harness::status::HookRecord};

const FRESH: Duration = Duration::from_secs(5);
/// How often a record whose state stands is written again for its heartbeat:
/// each write wakes the worker. Well inside the worker's own 5 s freshness
/// (`crates/agents/src/agents/native.rs`): at 5 s, a record went stale for a
/// moment before each beat, and its chat flipped stale and back.
const BEAT: Duration = Duration::from_secs(2);
/// How long a poll of the Mod's is left open for a command. Each request makes
/// Claude read the file of every session in its folder, so an idle Mod sends few.
/// Below Claude's own limit of a request, 30 s. A Claude that hangs, not stopped by
/// a signal, reads live for this and [`FRESH`] more.
const HOLD: Duration = Duration::from_secs(20);
/// The same while the session is idle: each request wakes Claude's threads a hundred
/// times. Below the limit the Mod sets its poll (`POLL_MS`).
const QUIET_HOLD: Duration = Duration::from_secs(60);
/// How long Claude's transcript may take to tell of a switch its header names or of a
/// compaction that ended, and how often it is looked at meanwhile. Claude writes it about
/// 0.15 s after.
const SWITCH_WAIT: Duration = Duration::from_secs(2);
const SWITCH_LOOK: Duration = Duration::from_millis(50);
/// How long, and how often, a line that took longer is still looked for.
const SWITCH_LATE: Duration = Duration::from_secs(60);
const SWITCH_LATE_LOOK: Duration = Duration::from_secs(1);
/// How often a helper removes records its root's gone helpers left;
/// `VENDETTA_TEST_CLAUDE_PRUNE_MS` in a test.
const PRUNE_EVERY: Duration = Duration::from_secs(60);
const COMMAND_TIME: Duration = Duration::from_secs(2);
/// A slash command: Claude may take a while over one it runs at once, and the
/// Mod looks for a dialog it opened meanwhile. The Mod settles one that still
/// runs sooner than this, by the `left_ms` it is handed.
const SLASH_TIME: Duration = Duration::from_secs(8);
/// An interrupt: the Mod waits up to 2 s for a turn whose tools it refused to
/// end, then settles; the helper outlasts that wait. The worker allows 10 s.
const INTERRUPT_TIME: Duration = Duration::from_secs(5);
const BODY_LIMIT: usize = 256 * 1024;
const EXTERNAL_LIMIT: usize = 128 * 1024;
/// What the open approvals an inspection names take of that together.
const MAX_APPROVALS_BYTES: usize = 96 * 1024;
/// A command list is larger than any other reply.
const COMMANDS_LIMIT: usize = 512 * 1024;
const IO_TIME: Duration = Duration::from_millis(250);
/// Prompt fates the helper keeps for the worker.
const MAX_FATES: usize = 64;

mod host;
mod limit;
mod pipe;
mod reads;
mod transport;
mod wire;

use host::Host;
use transport::{DeadlineReader, Socket, http, read_line, respond_http};
#[cfg(test)]
use transport::{SocketOwner, lifetime_gone, readable, reclaim_socket};
#[cfg(test)]
use wire::*;
use wire::{Asked, Bootstrap, Identity};

/// How long the wait is told, at most: Claude retries the fetch for less.
pub(super) const POLICY_WAIT_FOR: Duration = Duration::from_secs(120);

/// The background shells Claude runs for the session `root`, by task id: its
/// child processes whose output goes to `tasks/<id>.output`, as Claude names it.
pub(super) fn background_shells(root: u32) -> Vec<(String, u32)> {
    vendetta_harness::serving::children(root)
        .into_iter()
        .filter_map(|pid| {
            let output = vendetta_protocol_rt::process::descriptor(pid, 1)?;
            Some((task_id(&output)?, pid))
        })
        .collect()
}

/// The task id a background shell's output file `tasks/<id>.output` names.
pub(super) fn task_id(output: &Path) -> Option<String> {
    let parent = output.parent()?.file_name()?;
    let id = output.file_name()?.to_str()?.strip_suffix(".output")?;
    (parent == "tasks" && !id.is_empty()).then(|| id.to_owned())
}

/// The harness this helper serves.
pub(super) const ID: &str = "claude";

/// Whether process `name` with arguments `args` is a Claude this helper serves.
/// Claude's own rules first, then the program its worker runs it through.
pub(super) fn is_claude(name: &str, args: &[u8]) -> bool {
    use vendetta_harness::{Plugin, detect};
    let claude = &vendetta_harness_claude::Claude;
    detect::identifies(&claude.declaration().detect, name, args)
        || detect::own(claude).is_some_and(|detect| detect::identifies(&detect, name, args))
}

/// This helper is the exact direct child of the Claude root `root` started at `start`.
pub(super) fn verify_self(root: u32, start: &str) -> Result<()> {
    native::verify_root(root, start, is_claude)?;
    native::verify_child(std::process::id(), root)
}

pub(super) fn uid() -> u32 {
    vendetta_protocol_rt::process::uid()
}
pub(super) fn parent(pid: u32) -> Result<u32> {
    vendetta_protocol_rt::process::info(pid)
        .map(|(parent, _)| parent)
        .context("Missing process parent")
}
/// Whether Claude was started with a display name (`-n`/`--name`).
pub(super) fn named(args: &[u8]) -> bool {
    args.split(|byte| *byte == 0)
        .take_while(|arg| *arg != b"--")
        .any(|arg| arg == b"-n" || arg == b"--name" || arg.starts_with(b"--name="))
}
/// The last known state, its question, session, and time an earlier helper of
/// this root recorded: a new helper is no activity.
/// What a record last said, and when that last changed.
#[derive(Clone)]
pub(super) struct Observed {
    pub(super) state: State,
    pub(super) question: bool,
    pub(super) session: String,
    /// The id of the dialog open in Claude's terminal; `None` when unknown,
    /// as an earlier helper's record does not say.
    pub(super) dialog: Option<Option<String>>,
    /// The open approvals' ids; `None` when unknown, as `dialog`.
    pub(super) approvals: Option<Vec<String>>,
    /// When the newest of them opened.
    pub(super) approval_ms: Option<i64>,
    /// The turn it was in, where the Mod named one.
    pub(super) turn: Option<String>,
    /// The permission mode last reported, kept while a snapshot omits it.
    pub(super) permission_mode: Option<String>,
    /// When the model or effort last changed.
    pub(super) choice_ms: Option<i64>,
    /// When the compaction it was in began.
    pub(super) compacting_ms: Option<i64>,
    /// When the helper that said so was last there.
    pub(super) heard: i64,
    pub(super) at: i64,
}

pub(super) fn carried(records: &[(PathBuf, bool)], root: u32, start: &str) -> Option<Observed> {
    records
        .iter()
        .filter_map(|(path, _)| {
            let meta = fs::symlink_metadata(path).ok()?;
            if !meta.is_file() || meta.len() > 64 * 1024 {
                return None;
            }
            let record: NativeRecord = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
            let hook = &record.hook;
            if hook.provider != ID || hook.pid != root || hook.process_start != start {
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
                heard: record.hook.heartbeat_ms,
                at: record.hook.updated_ms,
            })
        })
}

/// The work of `background` that only the Mod can name: the helper finds the
/// shells itself.
pub(super) fn without_shells(background: &[Background]) -> Vec<Background> {
    background
        .iter()
        .filter(|work| work.kind != BackgroundKind::Shell)
        .cloned()
        .collect()
}

/// The session the root's newest earlier helper served, and the work its Mod
/// last named there.
pub(super) fn working(
    records: &[(PathBuf, bool)],
    root: u32,
    start: &str,
) -> (String, Vec<Background>) {
    records
        .iter()
        .filter_map(|(path, _)| NativeRecord::read(path))
        .map(|record| record.hook)
        .filter(|hook| hook.provider == ID && hook.pid == root && hook.process_start == start)
        .max_by_key(|hook| hook.heartbeat_ms)
        .map(|hook| (hook.session_id, without_shells(&hook.background)))
        .unwrap_or_default()
}

/// The first session of the root, as its earlier helpers' `records` have it.
pub(super) fn first_session(records: &[(PathBuf, bool)], root: u32, start: &str) -> Option<String> {
    records
        .iter()
        .filter_map(|(path, _)| NativeRecord::read(path))
        .filter(|record| {
            let hook = &record.hook;
            hook.provider == ID && hook.pid == root && hook.process_start == start
        })
        .min_by_key(|record| record.hook.heartbeat_ms)
        .map(|record| record.first_session)
        .filter(|session| !session.is_empty())
}

/// The records earlier helpers of the root left in `records`.
pub(super) fn earlier(records: &Path, root: u32, start: &str, own: &Path) -> Vec<(PathBuf, bool)> {
    earlier_records(records, ID, root, start, own)
}

pub(super) fn prune(records: &[(PathBuf, bool)]) {
    for (path, gone) in records {
        if *gone {
            let _ = fs::remove_file(path);
        }
    }
}

pub(super) fn peer(stream: &UnixStream) -> Result<(u32, u32)> {
    vendetta_protocol_rt::process::peer(stream).context("Missing peer identity")
}
pub(super) fn valid_session(session: &str) -> bool {
    !session.is_empty() && session.len() <= 4096 && !session.chars().any(char::is_control)
}
pub(super) fn valid_cwd(cwd: &str) -> bool {
    cwd.len() <= 4096 && Path::new(cwd).is_absolute() && !cwd.contains('\0')
}
/// Writes `bytes` to the record at `path` whole, through a temporary of
/// this process's and this write's own (one a crash left never blocks it),
/// remade with its folder when that went; the record's metadata.
pub(super) fn store(path: &Path, bytes: &[u8]) -> Result<fs::Metadata> {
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

pub(super) fn private_dir(path: &Path) -> Result<()> {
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

pub(super) fn nonce() -> Result<String> {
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

pub(super) fn wait_listeners(
    control: &UnixListener,
    external: &UnixListener,
    held: Option<&UnixStream>,
    pipe: Option<i32>,
    deadline: Instant,
) -> std::io::Result<()> {
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    unsafe extern "C" {
        fn poll(fds: *mut PollFd, count: std::ffi::c_ulong, timeout: i32) -> i32;
    }
    let mut descriptors = [
        PollFd {
            fd: control.as_raw_fd(),
            events: 1,
            revents: 0,
        },
        PollFd {
            fd: external.as_raw_fd(),
            events: 1,
            revents: 0,
        },
        // Closed by Claude; poll skips a negative descriptor.
        PollFd {
            fd: held.map_or(-1, AsRawFd::as_raw_fd),
            events: 1,
            revents: 0,
        },
        PollFd {
            fd: pipe.unwrap_or(-1),
            events: 1,
            revents: 0,
        },
    ];
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Ok(());
        };
        let timeout = remaining
            .as_millis()
            .saturating_add(1)
            .min(i32::MAX as u128) as i32;
        let result = unsafe {
            poll(
                descriptors.as_mut_ptr(),
                descriptors.len() as std::ffi::c_ulong,
                timeout,
            )
        };
        if result >= 0 {
            if descriptors[..2]
                .iter()
                .any(|descriptor| descriptor.revents & (8 | 16 | 32) != 0)
            {
                return Err(std::io::Error::other("Bridge listener became unavailable"));
            }
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// How long the Mod has to settle a command.
pub(super) fn command_time(command: &Value, slash: bool) -> Duration {
    if slash {
        vendetta_protocol::deadline("CLAUDE_SLASH", SLASH_TIME)
    } else if command["op"] == "interrupt" {
        INTERRUPT_TIME
    } else {
        COMMAND_TIME
    }
}
fn wake_deadline(host: &Host, health: Instant) -> Instant {
    let mut deadline = health;
    if let Some(pending) = &host.pending {
        deadline = deadline.min(pending.deadline);
    }
    if let Some(switching) = &host.switching {
        deadline = deadline.min(switching.look);
    }
    if let Some(compacted) = &host.compacted {
        deadline = deadline.min(compacted.look);
    }
    if let Some(due) = host.reads.due() {
        deadline = deadline.min(due);
    }
    if let Some(held) = &host.held {
        deadline = deadline.min(held.since + host.hold_for(held));
    } else if let Some(healthy) = host.healthy {
        deadline = deadline.min(healthy + FRESH);
    }
    deadline
}

/// `bridge-note`: the Mod tells its helper that Claude refuses its posts until
/// the organization policy loads. Started by the Mod, as `bridge` is, it says so
/// on the helper's external socket, which Claude's policy does not gate.
pub(crate) fn note() -> Result<()> {
    #[derive(Deserialize)]
    struct Note {
        v: u8,
        session_id: String,
    }
    let root = parent(std::process::id())?;
    let start = vendetta_protocol_rt::process::process_start(root);
    verify_self(root, &start)?;
    let mut stdin = std::io::stdin().lock();
    let bytes = read_line(
        &mut DeadlineReader {
            reader: &mut stdin,
            deadline: Instant::now() + Duration::from_secs(3),
        },
        4 * 1024,
    )?;
    let note: Note =
        serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("Invalid bridge note"))?;
    ensure!(
        note.v == 1 && valid_session(&note.session_id),
        "Invalid bridge note"
    );
    let socket = native::directory()?.join(format!("claude-{root}-{start}.sock"));
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(IO_TIME))?;
    stream.set_write_timeout(Some(IO_TIME))?;
    let request = json!({"v": 1, "op": "policy_wait", "identity": {
        "provider": ID, "pid": root, "process_start": start, "session_id": note.session_id}});
    stream.write_all(format!("{request}\n").as_bytes())?;
    let answer = read_line(
        &mut std::io::BufReader::new(DeadlineReader {
            reader: &mut stream,
            deadline: Instant::now() + IO_TIME,
        }),
        4 * 1024,
    )?;
    let answer: Value = serde_json::from_slice(&answer)?;
    ensure!(answer["ok"] == true, "The helper refused the note");
    Ok(())
}

/// The Mod is gone, or takes nothing any more: one still there starts the next helper.
fn end(host: &mut Host) -> Result<()> {
    host.invalidate();
    let _ = host.persist();
    Ok(())
}

pub(crate) fn run() -> Result<()> {
    let root = parent(std::process::id())?;
    let start = vendetta_protocol_rt::process::process_start(root);
    verify_self(root, &start)?;
    // Duplicate the inherited descriptor without closing or buffering the caller's stdin.
    let stdin = unsafe { std::os::fd::BorrowedFd::borrow_raw(0) }.try_clone_to_owned()?;
    let mut stdin = fs::File::from(stdin);
    // Byte by byte: what follows the first line is the pipe's.
    let bootstrap_bytes = read_line(
        &mut DeadlineReader {
            reader: &mut stdin,
            deadline: Instant::now() + Duration::from_secs(3),
        },
        16 * 1024,
    )?;
    let bootstrap: Bootstrap = serde_json::from_slice(&bootstrap_bytes)
        .map_err(|_| anyhow::anyhow!("Invalid bridge bootstrap"))?;
    ensure!(
        bootstrap.v == 1 && valid_session(&bootstrap.session_id) && valid_cwd(&bootstrap.cwd),
        "Invalid bridge bootstrap"
    );
    let directory = native::directory()?;
    private_dir(&directory)?;
    // Rewritten each beat, so in memory; one the folder refuses is written
    // as the folder allows ([`store`]), the session unknown meanwhile.
    let records = vendetta_protocol_rt::records_directory();
    let _ = private_dir(&records);
    let helper_start = vendetta_protocol_rt::process::process_start(std::process::id());
    ensure!(!helper_start.is_empty(), "Missing helper lifetime");
    let control = Socket::bind(
        directory.join(format!(
            "claude-control-{}-{helper_start}.sock",
            std::process::id()
        )),
        root,
        &start,
        &helper_start,
    )?;
    let external = Socket::bind(
        directory.join(format!("claude-{root}-{start}.sock")),
        root,
        &start,
        &helper_start,
    )?;
    let hook = records.join(format!(
        "{}{}-{helper_start}.json",
        native::record_prefix(ID, root, &start),
        std::process::id()
    ));
    let prior = earlier(&records, root, &start, &hook);
    let mut host = Host {
        first_session: first_session(&prior, root, &start)
            .unwrap_or_else(|| bootstrap.session_id.clone()),
        identity: Identity {
            provider: ID.to_string(),
            pid: root,
            process_start: start.clone(),
            session_id: bootstrap.session_id,
        },
        seq: 0,
        snapshot: None,
        healthy: None,
        pending: None,
        settled: None,
        hook,
        hook_inode: None,
        written: None,
        unwritten: false,
        observed: None,
        working: working(&prior, root, &start),
        commands: None,
        deliveries: VecDeque::new(),
        rows: VecDeque::new(),
        dialog_ends: VecDeque::new(),
        serving: HashMap::new(),
        shells: Vec::new(),
        policy_wait: None,
        held: None,
        out: Vec::new(),
        header: None,
        switching: None,
        compacted: None,
        switches: Default::default(),
        choice_ms: None,
        reads: reads::Reads::new(nonce()?),
        reads_along: false,
    };
    host.observed = carried(&prior, root, &start);
    host.choice_ms = host.observed.as_ref().and_then(|was| was.choice_ms);
    host.persist()?;
    // The state a replaced helper left reads until this one's Mod reports;
    // the next prune takes it.
    let now = chrono::Utc::now().timestamp_millis();
    let handing_over =
        |path: &Path| NativeRecord::read(path).is_some_and(|record| record.handing_over(now));
    let stale_earlier: Vec<_> = prior
        .into_iter()
        .filter(|(path, _)| !handing_over(path))
        .collect();
    prune(&stale_earlier);
    let prune_every = vendetta_protocol::timer("CLAUDE_PRUNE", PRUNE_EVERY);
    let mut prune_deadline = Instant::now() + prune_every;
    // A session named at launch keeps its name; the mod never retitles it.
    let named = vendetta_protocol_rt::process::command_line(root).is_some_and(|args| named(&args));
    let stdout = unsafe { std::os::fd::BorrowedFd::borrow_raw(1) }.try_clone_to_owned()?;
    let mut pipe = pipe::Pipe::new(stdin, fs::File::from(stdout))?;
    // `pipe`: it reads events here. A Mod of the release before posts them to the socket.
    pipe.send(&json!({"v":1,"control_socket":control.path,"identity":host.identity,"named":named,"pipe":true}))?;
    let executable = Executable::current()?;
    let mut health_deadline = Instant::now();
    loop {
        if Instant::now() >= health_deadline {
            // Upgraded, the Mod starts the next helper once this one ends: what
            // it last reported reads on meanwhile, never unknown.
            if executable.replaced() {
                let _ = host.write(true);
                host.invalidate();
                return Ok(());
            }
            if verify_self(root, &start).is_err() {
                return end(&mut host);
            }
            health_deadline = Instant::now() + Duration::from_secs(1);
            if vendetta_protocol_rt::process::suspended(root) {
                host.suspended();
            }
            // A shell starts or stops listening between the Mod's reports, and
            // while a poll is open nothing else renews the record's heartbeat.
            if host.judge_servers(Instant::now()) || host.held.is_some() {
                host.persist()?;
            }
            // A helper this one replaced may still have been exiting at start.
            if Instant::now() >= prune_deadline {
                prune(&earlier(&records, root, &start, &host.hook));
                prune_deadline = Instant::now() + prune_every;
            }
        }
        if host.healthy.is_some() && !host.fresh() {
            host.invalidate();
            host.persist()?;
        }
        if host
            .pending
            .as_ref()
            .is_some_and(|p| Instant::now() >= p.deadline)
        {
            host.expire();
        }
        match control.listener.accept() {
            Ok((mut stream, _)) => {
                let result = (|| {
                    // macOS hands on the listener's nonblocking mode.
                    stream.set_nonblocking(false)?;
                    ensure!(peer(&stream)? == (root, uid()), "Control peer mismatch");
                    native::verify_root(root, &start, is_claude)?;
                    let (path, body) = http(&mut stream)?;
                    let reply = host.control(&path, &body)?;
                    let holds = host.holds(&path, &body, &reply);
                    Ok((reply, holds))
                })();
                match result {
                    Ok((_, Some(poll))) => host.hold(Asked::Http(stream), &poll),
                    result => respond_http(&mut stream, result.map(|(reply, _)| reply)),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => (),
            Err(e) => return Err(e.into()),
        }
        let Ok(lines) = pipe.lines() else {
            return end(&mut host);
        };
        if !lines.is_empty() && native::verify_root(root, &start, is_claude).is_ok() {
            for line in lines {
                // One of no use to this helper is passed over, as a newer Mod's may be.
                let _ = host.heard(&line);
            }
        }
        if pipe.waits_on().is_none() {
            host.closed();
        }
        match external.listener.accept() {
            Ok((stream, _)) => {
                let _ = host.external(stream);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => (),
            Err(e) => return Err(e.into()),
        }
        host.settle_switch()?;
        host.serve_reads(Instant::now());
        host.release();
        for line in std::mem::take(&mut host.out) {
            if pipe.send(&line).is_err() {
                return end(&mut host);
            }
        }
        wait_listeners(
            &control.listener,
            &external.listener,
            host.held.as_ref().and_then(|held| match &held.asked {
                Asked::Http(stream) => Some(stream),
                Asked::Pipe(_) => None,
            }),
            pipe.waits_on(),
            wake_deadline(&host, health_deadline),
        )?;
    }
}

/// The running vendetta binary, to notice an upgrade replacing it.
pub(super) struct Executable {
    pub(super) path: PathBuf,
    pub(super) dev: u64,
    pub(super) ino: u64,
}

impl Executable {
    fn current() -> std::io::Result<Self> {
        use std::os::unix::fs::MetadataExt;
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

    fn replaced(&self) -> bool {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(&self.path).is_ok_and(|metadata| {
            metadata.is_file()
                && metadata.len() > 0
                && metadata.mode() & 0o111 != 0
                && (metadata.dev(), metadata.ino()) != (self.dev, self.ino)
        })
    }
}

/// Whether the login Claude keeps on this host was written after the
/// process that started at `process_start` read it: another session renewed
/// it, and a new process would use it. Linux keeps it in a file; elsewhere it
/// is never known.
pub(super) fn login_renewed(process_start: &str) -> bool {
    let Some(started) = vendetta_protocol_rt::process::started_ms(process_start) else {
        return false;
    };
    let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".claude")))
    else {
        return false;
    };
    renewed_after(&dir.join(".credentials.json"), started)
}

pub(super) fn renewed_after(credentials: &std::path::Path, started_ms: i64) -> bool {
    fs::metadata(credentials)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|at| i64::try_from(at.as_millis()).ok())
        .is_some_and(|at| at > started_ms)
}
#[cfg(test)]
mod tests;
