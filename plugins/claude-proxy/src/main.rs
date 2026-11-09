//! The admin's Claude login for every machine and instance, without a copy:
//! one Unix socket per target, which the worker names. Claude on the other
//! end sends no credential (its native socket mode); the socket and the
//! peer's uid name the target. Requests on the allow list get the admin's
//! current OAuth token and go to the API, streamed back. Only the admin's own
//! Claude refreshes the login (`claude auth status`), never this plugin.
mod forward;
mod token;

use anyhow::{Context, Result};
use clap::Parser;
use muxscope_protocol::{Client, Heartbeat, Topic};
use muxscope_ui_common::plugin::{load_config, terminating, watch_termination};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{ErrorKind, Write},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Connections served at once: per target, per uid (an instance's targets all
/// admit its one uid), and in all, so no uid can take every slot.
const PER_TARGET: usize = 32;
const PER_UID: usize = 96;
const IN_ALL: usize = 256;
const SOCKET: &str = "claude.sock";
/// Targets are read again on the worker's events (`claude_proxy`, a machine's
/// or a person's change), and this often besides.
const RESYNC: Duration = Duration::from_secs(10);
/// The refresh-ahead check.
const CHECK: Duration = Duration::from_secs(30);
/// A target used within this long keeps the login refreshed ahead.
const IN_USE: u64 = 2 * 3600 * 1000;
const ACTIVE: u64 = 2 * 60 * 1000;
const REFUSED_FOR: u64 = 3600 * 1000;

#[derive(Parser)]
#[command(
    name = "muxscope-claude-proxy",
    version,
    about = "The admin's Claude login for machines and instances; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $MUXSCOPE_CONFIG, then the Muxscope config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

/// `[plugins.claude-proxy]`.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    #[serde(rename = "enabled")]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    /// The admin's Claude credentials file.
    credentials: Option<PathBuf>,
    /// The admin's Claude, run as `claude auth status` to refresh.
    claude: Option<PathBuf>,
    /// The API: `https://api.anthropic.com`, or `http://` to loopback for tests.
    upstream: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    #[serde(rename = "claude-proxy")]
    proxy: Settings,
    #[serde(flatten)]
    _others: toml::Table,
}

fn expand(path: &Path, home: &Path) -> PathBuf {
    match path.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => path.to_path_buf(),
    }
}

/// One target as the worker names it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Target {
    id: String,
    kind: String,
    instance: Option<String>,
    machine: Option<String>,
    dir: PathBuf,
    uid: u32,
}

struct Live {
    target: Target,
    stop: Arc<AtomicBool>,
    stats: Arc<forward::Stats>,
    connections: Arc<Mutex<Vec<UnixStream>>>,
    open: Arc<AtomicUsize>,
    refused_ms: Arc<AtomicU64>,
    error: Option<String>,
    thread: Option<thread::JoinHandle<()>>,
}

struct Shared {
    upstream: forward::Upstream,
    login: Arc<token::Login>,
    slots: Arc<Slots>,
    my_uid: u32,
}

/// The connections open, in all and per uid.
#[derive(Default)]
struct Slots {
    counts: Mutex<(usize, std::collections::HashMap<u32, usize>)>,
}

/// One connection's place, given back when it ends.
struct Slot {
    slots: Arc<Slots>,
    target: Arc<AtomicUsize>,
    uid: u32,
}

impl Slots {
    /// A place for a connection of `uid` on a target with `target` open, or
    /// none when the target, the uid, or the proxy is full.
    fn take(self: &Arc<Self>, target: &Arc<AtomicUsize>, uid: u32) -> Option<Slot> {
        let mut counts = self.counts.lock().unwrap();
        let of_uid = counts.1.get(&uid).copied().unwrap_or(0);
        if counts.0 >= IN_ALL || of_uid >= PER_UID || target.load(Ordering::Acquire) >= PER_TARGET {
            return None;
        }
        counts.0 += 1;
        counts.1.insert(uid, of_uid + 1);
        target.fetch_add(1, Ordering::AcqRel);
        Some(Slot {
            slots: self.clone(),
            target: target.clone(),
            uid,
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.target.fetch_sub(1, Ordering::AcqRel);
        let mut counts = self.slots.counts.lock().unwrap();
        counts.0 -= 1;
        if let Some(of_uid) = counts.1.get_mut(&self.uid) {
            *of_uid -= 1;
            if *of_uid == 0 {
                counts.1.remove(&self.uid);
            }
        }
    }
}

fn peer_uid(stream: &UnixStream) -> Option<(u32, i32)> {
    let mut credentials = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt writes at most `length` bytes into `credentials`.
    let result = unsafe {
        libc::getsockopt(
            std::os::fd::AsRawFd::as_raw_fd(stream),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut credentials).cast(),
            &mut length,
        )
    };
    (result == 0).then_some((credentials.uid, credentials.pid))
}

/// Whether a connection's peer is the target's uid.
fn admitted(stream: &UnixStream, uid: u32) -> Result<(), Option<(u32, i32)>> {
    match peer_uid(stream) {
        Some((peer, _)) if peer == uid => Ok(()),
        other => Err(other),
    }
}

/// The target's folder and its socket, made afresh: 0700 and 0600 for the
/// admin's own targets; 2750 and 0660 under an instance's folder, whose group
/// and setgid bit each new folder takes from the one above. Those folders are
/// never chmodded: the admin is not in the instance's group, and the kernel
/// clears setgid on such a chmod, which would hand everything below the
/// admin's own group and shut the instance out.
fn bind(target: &Target, my_uid: u32) -> Result<UnixListener> {
    use std::os::unix::fs::MetadataExt;
    let own = target.uid == my_uid;
    let mut missing = Vec::new();
    let mut folder = target.dir.as_path();
    while !folder.exists() {
        missing.push(folder.to_path_buf());
        folder = folder.parent().context("The target folder has no parent")?;
    }
    let group = std::fs::metadata(folder)?.gid();
    for folder in missing.iter().rev() {
        std::fs::DirBuilder::new()
            .mode(if own { 0o700 } else { 0o750 })
            .create(folder)
            .with_context(|| format!("Make {}", folder.display()))?;
        if own {
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    if !own {
        let meta = std::fs::metadata(&target.dir)?;
        anyhow::ensure!(
            meta.gid() == group && meta.mode() & 0o2050 == 0o2050,
            "{} must be setgid and group-readable in the instance's group ({group})",
            target.dir.display()
        );
    }
    let path = target.dir.join(SOCKET);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if std::os::unix::fs::FileTypeExt::is_socket(&meta.file_type()) => {
            std::fs::remove_file(&path)?
        }
        Ok(_) => anyhow::bail!("{} is not a socket", path.display()),
        Err(_) => {}
    }
    let listener =
        UnixListener::bind(&path).with_context(|| format!("Listen on {}", path.display()))?;
    std::fs::set_permissions(
        &path,
        std::fs::Permissions::from_mode(if own { 0o600 } else { 0o660 }),
    )?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

fn start(target: Target, shared: &Arc<Shared>, last_used: u64) -> Live {
    let stats = Arc::new(forward::Stats::default());
    stats.last_used_ms.store(last_used, Ordering::Relaxed);
    let mut live = Live {
        target: target.clone(),
        stop: Arc::new(AtomicBool::new(false)),
        stats,
        connections: Arc::new(Mutex::new(Vec::new())),
        open: Arc::new(AtomicUsize::new(0)),
        refused_ms: Arc::new(AtomicU64::new(0)),
        error: None,
        thread: None,
    };
    let listener = match bind(&target, shared.my_uid) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("muxscope-claude-proxy: {}: {error:#}", target.id);
            live.error = Some(format!("{error:#}"));
            return live;
        }
    };
    let (stop, stats, connections, open, refused) = (
        live.stop.clone(),
        live.stats.clone(),
        live.connections.clone(),
        live.open.clone(),
        live.refused_ms.clone(),
    );
    let shared = shared.clone();
    live.thread = thread::Builder::new()
        .name(format!("claude-proxy {}", target.id))
        .spawn(move || {
            accept(
                listener,
                target,
                shared,
                stop,
                stats,
                connections,
                open,
                refused,
            )
        })
        .ok();
    live
}

#[allow(clippy::too_many_arguments)]
fn accept(
    listener: UnixListener,
    target: Target,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    stats: Arc<forward::Stats>,
    connections: Arc<Mutex<Vec<UnixStream>>>,
    open: Arc<AtomicUsize>,
    refused: Arc<AtomicU64>,
) {
    while !stop.load(Ordering::Acquire) {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(25));
                continue;
            }
            Err(error) => {
                eprintln!("muxscope-claude-proxy: {} accept: {error}", target.id);
                thread::sleep(Duration::from_millis(200));
                continue;
            }
        };
        let _ = stream.set_nonblocking(false);
        if let Err(peer) = admitted(&stream, target.uid) {
            let now = token::now_ms();
            if refused.swap(now, Ordering::Relaxed) + REFUSED_FOR <= now {
                let (uid, pid) = peer.map_or((None, None), |(uid, pid)| (Some(uid), Some(pid)));
                eprintln!(
                    "muxscope-claude-proxy: {} refused a connection from uid {uid:?} pid {pid:?}",
                    target.id
                );
            }
            continue;
        }
        let Some(slot) = shared.slots.take(&open, target.uid) else {
            let mut stream = stream;
            let body = r#"{"type":"error","error":{"type":"overloaded_error","message":"Muxscope's Claude proxy has too many connections"}}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 503 Service Unavailable\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            continue;
        };
        if let Ok(clone) = stream.try_clone() {
            let mut list = connections.lock().unwrap();
            list.retain(|stream| peer_uid(stream).is_some() && stream.peer_addr().is_ok());
            list.push(clone);
        }
        let context = forward::Connection {
            id: target.id.clone(),
            head_idle: forward::HEAD_IDLE,
            head_deadline: forward::HEAD_DEADLINE,
            upstream: shared.upstream.clone(),
            login: shared.login.clone(),
            stats: stats.clone(),
        };
        let spawned = thread::Builder::new()
            .name("claude-proxy conn".into())
            .spawn(move || {
                if let Err(error) = forward::serve(stream, &context) {
                    let text = format!("{error:#}");
                    if !text.contains("timed out")
                        && !text.contains("Resource temporarily unavailable")
                    {
                        eprintln!("muxscope-claude-proxy: {}: {text}", context.id);
                    }
                }
                drop(slot);
            });
        if spawned.is_err() {
            eprintln!(
                "muxscope-claude-proxy: {}: could not start a connection thread",
                target.id
            );
        }
    }
    let _ = std::fs::remove_file(target.dir.join(SOCKET));
}

fn stop(live: Live) {
    live.stop.store(true, Ordering::Release);
    for stream in live.connections.lock().unwrap().drain(..) {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    if let Some(thread) = live.thread {
        let _ = thread.join();
    }
}

fn state_of(live: &Live, now: u64) -> &'static str {
    if live.error.is_some() {
        "error"
    } else if live.thread.is_none() {
        "waiting"
    } else if live.refused_ms.load(Ordering::Relaxed) + REFUSED_FOR > now
        && live.refused_ms.load(Ordering::Relaxed) > 0
    {
        "refused"
    } else if live.stats.last_used_ms.load(Ordering::Relaxed) + ACTIVE > now {
        "active"
    } else {
        "ready"
    }
}

fn report(targets: &BTreeMap<String, Live>, login: &token::Login) -> Value {
    let now = token::now_ms();
    let (token, refresh, refreshed) = login.status();
    json!({
        "source": {
            "present": token.is_some(),
            "expires_ms": token.as_ref().and_then(|token| token.expires_ms),
            "refreshed_ms": refreshed,
            "refresh": refresh.map(token::Refresh::name),
        },
        "targets": targets.values().map(|live| {
            let used = live.stats.last_used_ms.load(Ordering::Relaxed);
            json!({
                "id": live.target.id,
                "kind": live.target.kind,
                "instance": live.target.instance,
                "machine": live.target.machine,
                "state": state_of(live, now),
                "last_used_ms": (used > 0).then_some(used),
                "requests": live.stats.requests.load(Ordering::Relaxed),
                "input_tokens": live.stats.input_tokens.load(Ordering::Relaxed),
                "output_tokens": live.stats.output_tokens.load(Ordering::Relaxed),
                "error": live.error,
            })
        }).collect::<Vec<_>>(),
    })
}

/// `last_used_ms` per target id, kept across restarts.
fn last_used_file() -> PathBuf {
    muxscope_protocol::state_directory().join("claude-proxy.json")
}

fn read_last_used() -> BTreeMap<String, u64> {
    std::fs::read(last_used_file())
        .ok()
        .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
        .and_then(|value| serde_json::from_value(value["last_used_ms"].clone()).ok())
        .unwrap_or_default()
}

fn write_last_used(targets: &BTreeMap<String, Live>) -> Result<()> {
    let map: BTreeMap<&str, u64> = targets
        .iter()
        .filter_map(|(id, live)| {
            let used = live.stats.last_used_ms.load(Ordering::Relaxed);
            (used > 0).then_some((id.as_str(), used))
        })
        .collect();
    let path = last_used_file();
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, json!({"last_used_ms": map}).to_string())?;
    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(&temporary, &path)?;
    Ok(())
}

/// A worker with an instance stamp belongs to an instance, which uses the
/// admin's proxy.
fn instance_stamp(home: &Path) -> bool {
    home.join(".local/share/muxscope/instance.json").exists()
}

fn main() {
    if let Err(error) = run() {
        eprintln!("muxscope-claude-proxy: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let config: Config = load_config(cli.config.as_deref())?;
    let settings = config.plugins.proxy;
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    let client = Client::from_env("claude-proxy")?;
    let heartbeat = Heartbeat::new("Claude proxy", Duration::from_secs(120));
    if instance_stamp(&home) {
        client.call("report_health", json!({"state": "unavailable"}))?;
        eprintln!("muxscope-claude-proxy: instances use the admin's proxy; idle");
        while !terminating() && !client.closed() {
            heartbeat.beat();
            thread::sleep(Duration::from_secs(1));
        }
        return Ok(());
    }
    let upstream = forward::Upstream::parse(
        settings
            .upstream
            .as_deref()
            .unwrap_or("https://api.anthropic.com"),
    )?;
    let credentials = expand(
        settings
            .credentials
            .as_deref()
            .unwrap_or(Path::new("~/.claude/.credentials.json")),
        &home,
    );
    let claude = expand(
        settings
            .claude
            .as_deref()
            .unwrap_or(Path::new("~/.local/bin/claude")),
        &home,
    );
    let login = Arc::new(token::Login::new(credentials, claude, Some(&home)));
    // SAFETY: getuid has no failure mode.
    let my_uid = unsafe { libc::getuid() };
    let shared = Arc::new(Shared {
        upstream,
        login: login.clone(),
        slots: Arc::new(Slots::default()),
        my_uid,
    });
    client.subscribe(&[Topic::ClaudeProxy, Topic::Machines, Topic::People])?;
    client.call("report_health", json!({"state": "running"}))?;
    let mut targets: BTreeMap<String, Live> = BTreeMap::new();
    let mut last_used = read_last_used();
    let mut synced = Instant::now() - RESYNC;
    let mut checked = Instant::now();
    let mut reported = String::new();
    let mut saved = String::new();
    // The first report goes at once, and again whenever the targets change.
    let mut report_at = Instant::now() - Duration::from_secs(2);
    while !terminating() {
        heartbeat.beat();
        anyhow::ensure!(!client.closed(), "Control connection closed");
        let event = client.next_event(Duration::from_millis(500))?;
        if event.is_some() || synced.elapsed() >= RESYNC {
            synced = Instant::now();
            let listed = client.call("claude_proxy_targets", json!({}))?;
            let wanted: Vec<Target> = serde_json::from_value(listed["targets"].clone())
                .context("The worker's targets")?;
            let wanted: BTreeMap<String, Target> = wanted
                .into_iter()
                .map(|target| (target.id.clone(), target))
                .collect();
            let gone: Vec<String> = targets
                .iter()
                .filter(|(id, live)| wanted.get(*id) != Some(&live.target) || live.thread.is_none())
                .map(|(id, _)| id.clone())
                .collect();
            for id in gone {
                if let Some(live) = targets.remove(&id) {
                    last_used.insert(id.clone(), live.stats.last_used_ms.load(Ordering::Relaxed));
                    stop(live);
                }
            }
            if targets.keys().ne(wanted.keys()) {
                report_at = Instant::now() - Duration::from_secs(2);
            }
            for (id, target) in wanted {
                if let std::collections::btree_map::Entry::Vacant(entry) = targets.entry(id) {
                    let used = last_used.get(entry.key()).copied().unwrap_or(0);
                    entry.insert(start(target, &shared, used));
                }
            }
        }
        if checked.elapsed() >= CHECK {
            checked = Instant::now();
            let now = token::now_ms();
            if targets
                .values()
                .any(|live| live.stats.last_used_ms.load(Ordering::Relaxed) + IN_USE > now)
            {
                login.refresh_ahead();
            }
        }
        if report_at.elapsed() >= Duration::from_secs(2) {
            report_at = Instant::now();
            let value = report(&targets, &login);
            let text = value.to_string();
            if text != reported {
                client.call("claude_proxy_report", value)?;
                reported = text;
            }
            let used: Vec<u64> = targets
                .values()
                .map(|live| live.stats.last_used_ms.load(Ordering::Relaxed))
                .collect();
            let key = format!("{used:?}");
            if key != saved {
                if let Err(error) = write_last_used(&targets) {
                    eprintln!("muxscope-claude-proxy: keep last use: {error:#}");
                }
                saved = key;
            }
        }
    }
    for (_, live) in std::mem::take(&mut targets) {
        stop(live);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instance_target_keeps_its_folder_group_and_is_never_chmodded() {
        use std::os::unix::fs::MetadataExt;
        let directory = tempfile::tempdir().unwrap();
        let instance = directory.path().join("ana");
        std::fs::create_dir(&instance).unwrap();
        std::fs::set_permissions(&instance, std::fs::Permissions::from_mode(0o2750)).unwrap();
        let group = std::fs::metadata(&instance).unwrap().gid();
        let me = unsafe { libc::geteuid() };
        let target = |dir: PathBuf| Target {
            id: "instance:ana/machine:shop".into(),
            kind: "machine".into(),
            instance: Some("ana".into()),
            machine: Some("shop".into()),
            dir,
            uid: me + 1,
        };
        let shop = instance.join("machines/shop");
        drop(bind(&target(shop.clone()), me).unwrap());
        for folder in [instance.join("machines"), shop.clone()] {
            let meta = std::fs::metadata(&folder).unwrap();
            assert_eq!(meta.gid(), group);
            assert_eq!(
                meta.mode() & 0o2050,
                0o2050,
                "{} lost setgid",
                folder.display()
            );
        }
        let socket = std::fs::metadata(shop.join(SOCKET)).unwrap();
        assert_eq!((socket.gid(), socket.mode() & 0o777), (group, 0o660));
        // A folder that lost its setgid bit is refused, not served.
        let broken = instance.join("host");
        std::fs::create_dir(&broken).unwrap();
        std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o750)).unwrap();
        let error = bind(&target(broken), me).expect_err("a folder without setgid was served");
        assert!(error.to_string().contains("must be setgid"), "{error:#}");
    }

    #[test]
    fn no_uid_takes_every_connection() {
        let slots = Arc::new(Slots::default());
        let targets: Vec<Arc<AtomicUsize>> = (0..8).map(|_| Arc::default()).collect();
        // One uid fills a target, then its other targets up to its own limit.
        let mut held = Vec::new();
        for target in &targets {
            while let Some(slot) = slots.take(target, 2001) {
                held.push(slot);
            }
        }
        assert_eq!(held.len(), PER_UID, "one uid took more than its share");
        assert_eq!(targets[0].load(Ordering::Acquire), PER_TARGET);
        // Another uid, such as the admin's machines, still gets in.
        let admin = Arc::default();
        let other = slots.take(&admin, 1000).expect("the admin was shut out");
        drop(held.pop());
        let again = slots.take(&targets[7], 2001);
        assert!(again.is_some(), "a freed slot was not given back");
        drop(other);
        drop(held);
        let counts = slots.counts.lock().unwrap();
        assert_eq!(
            (counts.0, counts.1.len()),
            (1, 1),
            "only the slot still held counts"
        );
    }

    #[test]
    fn the_peer_uid_decides() {
        let (a, _b) = UnixStream::pair().unwrap();
        // SAFETY: getuid has no failure mode.
        let me = unsafe { libc::getuid() };
        assert!(admitted(&a, me).is_ok());
        let refused = admitted(&a, me + 1).unwrap_err();
        assert_eq!(refused.map(|(uid, _)| uid), Some(me));
    }

    #[test]
    fn bind_makes_private_folders_and_replaces_a_stale_socket() {
        let directory = tempfile::tempdir().unwrap();
        // SAFETY: getuid has no failure mode.
        let me = unsafe { libc::getuid() };
        let target = Target {
            id: "machine:m".into(),
            kind: "machine".into(),
            instance: None,
            machine: Some("m".into()),
            dir: directory.path().join("machines/m/claude"),
            uid: me,
        };
        let first = bind(&target, me).unwrap();
        drop(first);
        let _second = bind(&target, me).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode(&target.dir), 0o700);
        assert_eq!(mode(&target.dir.join(SOCKET)), 0o600);
        std::fs::remove_file(target.dir.join(SOCKET)).unwrap();
        std::fs::write(target.dir.join(SOCKET), "not a socket").unwrap();
        assert!(
            bind(&target, me).is_err(),
            "a file that is not a socket stays"
        );
        let other = Target {
            uid: me + 1,
            dir: directory.path().join("instance/host"),
            ..target
        };
        // `instance add` makes the instance's folder setgid in its group.
        std::fs::create_dir(directory.path().join("instance")).unwrap();
        std::fs::set_permissions(
            directory.path().join("instance"),
            std::fs::Permissions::from_mode(0o2750),
        )
        .unwrap();
        let _listener = bind(&other, me).unwrap();
        assert_eq!(mode(&other.dir), 0o2750);
        assert_eq!(mode(&other.dir.join(SOCKET)), 0o660);
    }
}
