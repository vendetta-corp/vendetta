//! The Claude Mod's helper (`vendetta-harness-claude bridge`), the Mod's
//! private transport to the worker. Sensitive snapshots and commands never
//! leave memory.
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::{
        fd::AsRawFd,
        unix::net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use vendetta_harness::native::{self, NativeRecord};
use vendetta_keeper::transport::{DeadlineReader, Socket, read_line};
use vendetta_keeper::wire::Identity;
use vendetta_keeper::{
    Executable, FRESH, IO_TIME, earlier, parent, peer, private_dir, prune, uid, valid_session,
};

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
/// How often a helper removes records its root's gone helpers left, and looks whether
/// its Mod is the installed one;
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

mod host;
mod http;
mod jobs;
mod keep;
mod limit;
mod pipe;
mod side;
mod wire;

use host::Mod;
use http::{http, respond_http};
use side::Told;
use wire::{Asked, Bootstrap};

/// `keep`: a Claude without a terminal ([`keep::Keeper`]).
pub(crate) fn keep(arguments: &[String]) -> Result<()> {
    vendetta_keeper::keep::run::<keep::Keeper>(arguments)
}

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

/// Whether Claude was started with a display name (`-n`/`--name`).
pub(super) fn named(args: &[u8]) -> bool {
    args.split(|byte| *byte == 0)
        .take_while(|arg| *arg != b"--")
        .any(|arg| arg == b"-n" || arg == b"--name" || arg.starts_with(b"--name="))
}

pub(super) fn valid_cwd(cwd: &str) -> bool {
    cwd.len() <= 4096 && Path::new(cwd).is_absolute() && !cwd.contains('\0')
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
fn wake_deadline(host: &Mod, health: Instant) -> Instant {
    let mut deadline = health;
    if let Some(pending) = &host.pending {
        deadline = deadline.min(pending.deadline);
    }
    if let Some(switching) = &host.own.switching {
        deadline = deadline.min(switching.look);
    }
    if let Some(compacted) = &host.own.compacted {
        deadline = deadline.min(compacted.look);
    }
    if let Some(due) = host.reads.due() {
        deadline = deadline.min(due);
    }
    if let Some(held) = &host.own.held {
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
fn end(host: &mut Mod) -> Result<()> {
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
    let prior = earlier(&records, ID, root, &start, &hook);
    let identity = Identity {
        provider: ID.to_string(),
        pid: root,
        process_start: start.clone(),
        session_id: bootstrap.session_id,
    };
    let mut host = Mod::new(identity, hook, &prior)?;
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
            if host.judge_servers(Instant::now()) || host.own.held.is_some() {
                host.persist()?;
            }
            // A helper this one replaced may still have been exiting at start.
            if Instant::now() >= prune_deadline {
                prune(&earlier(&records, ID, root, &start, &host.hook));
                host.look_installed(
                    (crate::install::claude_folder().ok())
                        .and_then(|config| crate::install::installed_version(&config))
                        .as_deref(),
                )?;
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
            host.own.held.as_ref().and_then(|held| match &held.asked {
                Asked::Http(stream) => Some(stream),
                Asked::Pipe(_) => None,
            }),
            pipe.waits_on(),
            wake_deadline(&host, health_deadline),
        )?;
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
