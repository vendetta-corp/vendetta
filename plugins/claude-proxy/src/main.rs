//! The admin's Claude login for every machine and instance, without a copy:
//! one Unix socket per target, which the worker names. Claude on the other
//! end sends no credential (its native socket mode); the socket, mounted
//! into that target alone, names it. Requests on the allow list get the admin's
//! current OAuth token and go to the API, streamed back. Only the admin's own
//! Claude refreshes the login (`claude auth status`), never this plugin.
//! With `[plugins.claude-proxy.git]`, each target also gets `git.sock`, the
//! admin's git login for the configured hosts (`git.rs`), and the
//! `gitconfig` that sends its git there.
use muxscope_claude_proxy::{
    forward, git,
    listen::{
        Handler, Limits, Listener, REFUSED_FOR, Slots, Spot, listen, quiet_error, remove_stale,
        stop_listener, write_gitconfig,
    },
    share::{self, Picked, Sharing},
    token,
};

mod people;

use anyhow::{Context, Result};
use clap::Parser;
use muxscope_protocol::{Client, Event, Heartbeat, Topic};
use muxscope_ui_common::plugin::{load_config, terminating, watch_termination};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};

const CLAUDE_LIMITS: Limits = Limits {
    per_target: 32,
    per_person: 96,
    in_all: 256,
};
const GIT_LIMITS: Limits = Limits {
    per_target: 8,
    per_person: 24,
    in_all: 64,
};
const SOCKET: &str = "claude.sock";
/// Targets are read again on the worker's events (`claude_proxy`, a machine's
/// or a person's change), and this often besides.
const RESYNC: Duration = Duration::from_secs(10);
/// The refresh-ahead check.
const CHECK: Duration = Duration::from_secs(30);
/// A target used within this long keeps the login refreshed ahead.
const IN_USE: u64 = 2 * 3600 * 1000;
const ACTIVE: u64 = 2 * 60 * 1000;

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
    /// The admin's Claude, run as `claude auth status` to refresh; by default
    /// `claude` on `PATH`, else where Claude's installer puts it.
    claude: Option<PathBuf>,
    /// The API: `https://api.anthropic.com`, or `http://` to loopback for tests.
    upstream: Option<String>,
    /// The admin's git login: `[plugins.claude-proxy.git.hosts."HOST"]`.
    git: git::Settings,
    /// Where the admin's skills and MCP servers are read: `[plugins.claude-proxy.share]`.
    share: share::Settings,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    plugins: Plugins,
    /// A person's worker: they use the admin's proxy and serve none.
    person: Option<toml::Value>,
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

/// `claude` on `PATH`, else `~/.local/bin/claude`, where Claude's installer
/// puts it and a service's `PATH` often leaves out.
fn default_claude(path: Option<&std::ffi::OsStr>, home: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    path.into_iter()
        .flat_map(std::env::split_paths)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join("claude"))
        .find(|candidate| {
            std::fs::metadata(candidate)
                .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
        })
        .unwrap_or_else(|| home.join(".local/bin/claude"))
}

/// One target as the worker names it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Target {
    id: String,
    kind: String,
    instance: Option<String>,
    machine: Option<String>,
    dir: PathBuf,
    /// `dir` as the target's own processes see it: the mount in a machine.
    inside: PathBuf,
    /// Whether it gets the Claude login, the git login, or both.
    claude: bool,
    git: bool,
    /// The admin's skills and MCP servers picked for it.
    #[serde(default)]
    shared: Picked,
    /// The `muxscope` executable as its processes see it, which runs the
    /// MCP bridge there; none means nothing is shared with it.
    #[serde(default)]
    bridge: Option<PathBuf>,
}

impl Target {
    /// The same sockets: picks change without restarting them.
    fn same_sockets(&self, other: &Target) -> bool {
        Target {
            shared: Picked::default(),
            ..self.clone()
        } == Target {
            shared: Picked::default(),
            ..other.clone()
        }
    }

    fn spot(&self) -> Spot {
        Spot {
            id: self.id.clone(),
            dir: self.dir.clone(),
            inside: self.inside.clone(),
            // SAFETY: getuid has no failure mode.
            uid: unsafe { libc::getuid() },
            owner: self.instance.clone().unwrap_or_default(),
        }
    }
}

struct Live {
    target: Target,
    claude: Option<Listener>,
    git: Option<Listener>,
    stats: Arc<forward::Stats>,
    git_stats: Arc<git::Stats>,
    error: Option<String>,
    share: share::Served,
}

impl Live {
    /// Whether every socket it should have is served.
    fn complete(&self, git_on: bool) -> bool {
        (!self.target.claude || self.claude.is_some())
            && (!(self.target.git && git_on) || self.git.is_some())
    }

    fn refused_ms(&self) -> u64 {
        [&self.claude, &self.git]
            .into_iter()
            .flatten()
            .map(|listener| listener.refused_ms.load(Ordering::Relaxed))
            .max()
            .unwrap_or(0)
    }

    fn last_used_ms(&self) -> u64 {
        self.stats
            .last_used_ms
            .load(Ordering::Relaxed)
            .max(self.git_stats.last_used_ms.load(Ordering::Relaxed))
    }
}

struct Shared {
    upstream: muxscope_git_proxy::http::Upstream,
    login: Arc<token::Login>,
    slots: Arc<Slots>,
    git_hosts: Arc<Vec<git::Host>>,
    git_slots: Arc<Slots>,
}

fn start(target: Target, shared: &Arc<Shared>, last_used: u64) -> Live {
    let stats = Arc::new(forward::Stats::default());
    stats.last_used_ms.store(last_used, Ordering::Relaxed);
    let mut live = Live {
        target: target.clone(),
        claude: None,
        git: None,
        stats,
        git_stats: Arc::default(),
        error: None,
        share: share::Served::default(),
    };
    let mut errors = Vec::new();
    // Git first: once a machine sees claude.sock, its gitconfig is there too.
    let names: Vec<String> = shared
        .git_hosts
        .iter()
        .map(|host| host.name.clone())
        .collect();
    if target.git && !names.is_empty() {
        let (hosts, stats, id) = (
            shared.git_hosts.clone(),
            live.git_stats.clone(),
            target.id.clone(),
        );
        let handler: Handler = Arc::new(move |stream| {
            let context = git::Connection {
                id: id.clone(),
                hosts: hosts.clone(),
                stats: stats.clone(),
            };
            if let Err(error) = git::serve(stream, &context) {
                quiet_error(&context.id, &error);
            }
        });
        let served = listen(
            &target.spot(),
            git::SOCKET,
            &shared.git_slots,
            None,
            handler,
        )
        .and_then(|listener| {
            write_gitconfig(&target.spot(), &names)?;
            Ok(listener)
        });
        match served {
            Ok(listener) => live.git = Some(listener),
            Err(error) => errors.push(format!("git: {error:#}")),
        }
    } else {
        remove_stale(&target.dir, git::SOCKET);
        remove_stale(&target.dir, git::CONFIG);
    }
    if target.claude {
        let (upstream, login, stats, id) = (
            shared.upstream.clone(),
            shared.login.clone(),
            live.stats.clone(),
            target.id.clone(),
        );
        let handler: Handler = Arc::new(move |stream| {
            let context = forward::Connection {
                id: id.clone(),
                head_idle: forward::HEAD_IDLE,
                head_deadline: forward::HEAD_DEADLINE,
                upstream: upstream.clone(),
                login: login.clone(),
                stats: stats.clone(),
            };
            if let Err(error) = forward::serve(stream, &context) {
                quiet_error(&context.id, &error);
            }
        });
        let busy = r#"{"type":"error","error":{"type":"overloaded_error","message":"Muxscope's Claude proxy has too many connections"}}"#;
        match listen(&target.spot(), SOCKET, &shared.slots, Some(busy), handler) {
            Ok(listener) => live.claude = Some(listener),
            Err(error) => errors.push(format!("{error:#}")),
        }
    } else {
        remove_stale(&target.dir, SOCKET);
    }
    if !errors.is_empty() {
        let text = errors.join("; ");
        eprintln!("muxscope-claude-proxy: {}: {text}", target.id);
        live.error = Some(text);
    }
    live
}

/// Stops a target's sockets; `forget_git` also removes its `gitconfig`, when
/// the target no longer gets the git login (a plugin restart keeps it).
fn stop(live: Live, forget_git: bool) {
    Sharing::stop(live.share);
    for listener in [live.claude, live.git].into_iter().flatten() {
        stop_listener(listener);
    }
    if forget_git {
        remove_stale(&live.target.dir, git::CONFIG);
    }
}

fn state_of(live: &Live, now: u64) -> &'static str {
    let refused = live.refused_ms();
    if live.error.is_some() || live.share.error.is_some() {
        "error"
    } else if live.claude.is_none() && live.git.is_none() {
        "waiting"
    } else if refused > 0 && refused + REFUSED_FOR > now {
        "refused"
    } else if live.last_used_ms() + ACTIVE > now {
        "active"
    } else {
        "ready"
    }
}

fn report(targets: &BTreeMap<String, Live>, login: &token::Login, git: bool) -> Value {
    let now = token::now_ms();
    let (token, refresh, refreshed) = login.status();
    json!({
        "source": {
            "present": token.is_some(),
            "expires_ms": token.as_ref().and_then(|token| token.expires_ms),
            "refreshed_ms": refreshed,
            "refresh": refresh.map(token::Refresh::name),
            // Whether it serves the admin's git login: what people may take.
            "git": git,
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
                "error": live.error.clone().or_else(|| live.share.error.clone()),
                "git_requests": live.git_stats.requests.load(Ordering::Relaxed),
                "git_refused": live.git_stats.refused.load(Ordering::Relaxed),
                "git_last_used_ms": Some(live.git_stats.last_used_ms.load(Ordering::Relaxed))
                    .filter(|used| *used > 0),
                // Each shared server's sessions using it now; counts only.
                "mcp_in_use": live.share.in_use(),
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
    let person = config.person.is_some();
    let settings = config.plugins.proxy;
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    let client = Arc::new(Client::from_env("claude-proxy")?);
    let heartbeat = Heartbeat::new("Claude proxy", Duration::from_secs(120));
    if person {
        client.call("report_health", json!({"state": "unavailable"}))?;
        eprintln!("muxscope-claude-proxy: people use the admin's proxy; idle");
        while !terminating() && !client.closed() {
            heartbeat.beat();
            thread::sleep(Duration::from_secs(1));
        }
        return Ok(());
    }
    let upstream = muxscope_git_proxy::http::Upstream::parse(
        settings
            .upstream
            .as_deref()
            .unwrap_or("https://api.anthropic.com"),
    )
    .context("plugins.claude-proxy.upstream")?;
    let credentials = expand(
        settings
            .credentials
            .as_deref()
            .unwrap_or(Path::new("~/.claude/.credentials.json")),
        &home,
    );
    let claude = match settings.claude.as_deref() {
        Some(claude) => expand(claude, &home),
        None => default_claude(std::env::var_os("PATH").as_deref(), &home),
    };
    let login = Arc::new(token::Login::new(credentials, claude, Some(&home)));
    let git_hosts = Arc::new(git::hosts(settings.git)?);
    let git_on = !git_hosts.is_empty();
    let shared = Arc::new(Shared {
        upstream,
        login: login.clone(),
        slots: Slots::new(CLAUDE_LIMITS),
        git_hosts,
        git_slots: Slots::new(GIT_LIMITS),
    });
    let mut sharing = Sharing::new(
        &settings.share,
        &home,
        &muxscope_protocol::state_directory(),
    );
    client.subscribe(&[Topic::Proxy, Topic::Machines, Topic::People, Topic::UiCalls])?;
    client.call("report_health", json!({"state": "running"}))?;
    // The People screen's pickers: each person's skills and servers.
    let people = Arc::new(std::sync::Mutex::new(people::People::default()));
    people.lock().unwrap().contribute(&client)?;
    let mut pickers_built = Instant::now();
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
        match &event {
            Some(Event::UiWanted { plugin, page }) if plugin == people::PLUGIN => {
                if let Err(error) = people.lock().unwrap().wanted(&client, page) {
                    eprintln!("muxscope-claude-proxy: build {page}: {error:#}");
                }
                continue;
            }
            Some(Event::UiCall { call, plugin }) if plugin == people::PLUGIN => {
                // A share with a reload waits for it: never in this loop.
                let (client, people, call) = (client.clone(), people.clone(), *call);
                thread::Builder::new()
                    .name("people-call".into())
                    .spawn(move || {
                        let Ok(taken) = client.call("ui_take", json!({"call": call})) else {
                            return;
                        };
                        let reply = match people::call(&client, &taken) {
                            Ok((result, person)) => {
                                if let Err(error) = people.lock().unwrap().changed(&client, &person)
                                {
                                    eprintln!(
                                        "muxscope-claude-proxy: {person}'s picker: {error:#}"
                                    );
                                }
                                json!({"call": call, "result": result})
                            }
                            Err(error) => json!({"call": call, "error": format!("{error:#}")}),
                        };
                        if let Err(error) = client.call("ui_reply", reply) {
                            eprintln!("muxscope-claude-proxy: answer a call: {error:#}");
                        }
                    })
                    .context("Start a call")?;
                continue;
            }
            Some(Event::UiCall { .. } | Event::UiWanted { .. }) => continue,
            Some(Event::People) => pickers_built = Instant::now() - RESYNC,
            _ => {}
        }
        if pickers_built.elapsed() >= RESYNC {
            pickers_built = Instant::now();
            if let Ok(picker) = people.try_lock() {
                picker.refresh(&client);
            }
        }
        if event.is_some() || synced.elapsed() >= RESYNC {
            synced = Instant::now();
            let listed = client.call("proxy_targets", json!({}))?;
            let wanted: Vec<Target> = serde_json::from_value(listed["targets"].clone())
                .context("The worker's targets")?;
            let wanted: BTreeMap<String, Target> = wanted
                .into_iter()
                .map(|target| (target.id.clone(), target))
                .collect();
            let gone: Vec<String> = targets
                .iter()
                .filter(|(id, live)| {
                    wanted
                        .get(*id)
                        .is_none_or(|target| !target.same_sockets(&live.target))
                        || !live.complete(git_on)
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in gone {
                if let Some(live) = targets.remove(&id) {
                    last_used.insert(id.clone(), live.stats.last_used_ms.load(Ordering::Relaxed));
                    let forget_git = wanted.get(&id).is_none_or(|target| !target.git);
                    stop(live, forget_git);
                }
            }
            if targets.keys().ne(wanted.keys()) {
                report_at = Instant::now() - Duration::from_secs(2);
            }
            for (id, target) in wanted {
                match targets.entry(id) {
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        let used = last_used.get(entry.key()).copied().unwrap_or(0);
                        entry.insert(start(target, &shared, used));
                    }
                    // New picks, same sockets.
                    std::collections::btree_map::Entry::Occupied(mut entry) => {
                        entry.get_mut().target = target;
                    }
                }
            }
        }
        if let Some(items) = sharing.refresh() {
            client.call("share_items_report", items)?;
            pickers_built = Instant::now() - RESYNC;
        }
        for live in targets.values_mut() {
            let Some(bridge) = live.target.bridge.clone() else {
                continue;
            };
            let before = live.share.error.clone();
            sharing.sync(
                &mut live.share,
                &live.target.spot(),
                &live.target.shared,
                &bridge,
            );
            if live.share.error != before {
                report_at = Instant::now() - Duration::from_secs(2);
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
            let value = report(&targets, &login, git_on);
            let text = value.to_string();
            if text != reported {
                client.call("proxy_report", value)?;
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
        stop(live, false);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use muxscope_claude_proxy::listen::{admitted, bind};
    use std::{os::unix::net::UnixStream, sync::atomic::AtomicUsize};

    #[test]
    fn claude_is_found_on_path_else_where_its_installer_puts_it() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let (empty, bin) = (directory.path().join("empty"), directory.path().join("bin"));
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let claude = bin.join("claude");
        std::fs::write(&claude, "#!/bin/sh\n").unwrap();
        let home = Path::new("/home/someone");
        let path = std::env::join_paths([&empty, &bin]).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            default_claude(Some(&path), home),
            home.join(".local/bin/claude")
        );
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(default_claude(Some(&path), home), claude);
        assert_eq!(default_claude(None, home), home.join(".local/bin/claude"));
    }

    #[test]
    fn no_person_takes_every_connection() {
        let slots = Slots::new(CLAUDE_LIMITS);
        let targets: Vec<Arc<AtomicUsize>> = (0..8).map(|_| Arc::default()).collect();
        // One person fills a target, then their other targets up to their own limit.
        let mut held = Vec::new();
        for target in &targets {
            while let Some(slot) = slots.take(target, "ana") {
                held.push(slot);
            }
        }
        assert_eq!(
            held.len(),
            CLAUDE_LIMITS.per_person,
            "one person took more than their share"
        );
        assert_eq!(targets[0].load(Ordering::Acquire), CLAUDE_LIMITS.per_target);
        // Someone else, such as the admin's machines, still gets in.
        let admin = Arc::default();
        let other = slots.take(&admin, "").expect("the admin was shut out");
        drop(held.pop());
        let again = slots.take(&targets[7], "ana");
        assert!(again.is_some(), "a freed slot was not given back");
        drop(other);
        drop(held);
        assert_eq!(slots.held(), (1, 1), "only the slot still held counts");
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
        let target = Target {
            id: "machine:m".into(),
            kind: "machine".into(),
            instance: None,
            machine: Some("m".into()),
            dir: directory.path().join("machines/m/claude"),
            inside: "/run/muxscope-claude".into(),
            claude: true,
            git: true,
            shared: Picked::default(),
            bridge: None,
        };
        let first = bind(&target.spot(), SOCKET).unwrap();
        drop(first);
        let _second = bind(&target.spot(), SOCKET).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode(&target.dir), 0o700);
        assert_eq!(mode(&target.dir.join(SOCKET)), 0o600);
        std::fs::remove_file(target.dir.join(SOCKET)).unwrap();
        std::fs::write(target.dir.join(SOCKET), "not a socket").unwrap();
        assert!(
            bind(&target.spot(), SOCKET).is_err(),
            "a file that is not a socket stays"
        );
        // A person's target is as private as the admin's own.
        let theirs = Target {
            instance: Some("ana".into()),
            dir: directory.path().join("people/ana/targets/machines/shop"),
            ..target
        };
        let _listener = bind(&theirs.spot(), SOCKET).unwrap();
        assert_eq!(mode(&theirs.dir), 0o700);
        assert_eq!(mode(&theirs.dir.join(SOCKET)), 0o600);
        assert_eq!(theirs.spot().owner, "ana");
    }

    fn shared(git: &str) -> Arc<Shared> {
        let settings: git::Settings = toml::from_str(git).unwrap();
        Arc::new(Shared {
            upstream: muxscope_git_proxy::http::Upstream::parse("http://127.0.0.1:1").unwrap(),
            login: Arc::new(token::Login::new(
                "/nonexistent".into(),
                "/bin/false".into(),
                None,
            )),
            slots: Slots::new(CLAUDE_LIMITS),
            git_hosts: Arc::new(git::hosts(settings).unwrap()),
            git_slots: Slots::new(GIT_LIMITS),
        })
    }

    #[test]
    fn a_target_gets_the_sockets_and_gitconfig_of_its_logins_only() {
        let directory = tempfile::tempdir().unwrap();
        let target = Target {
            id: "machine:m".into(),
            kind: "machine".into(),
            instance: None,
            machine: Some("m".into()),
            dir: directory.path().join("m"),
            inside: "/run/muxscope-claude".into(),
            claude: true,
            git: true,
            shared: Picked::default(),
            bridge: None,
        };
        let with_git =
            shared("[hosts.\"git.example.dev\"]\nusername = \"o\"\ntoken = { env = \"T\" }\n");
        let live = start(target.clone(), &with_git, 0);
        assert!(live.error.is_none(), "{:?}", live.error);
        assert!(live.complete(true));
        let config = std::fs::read_to_string(target.dir.join(git::CONFIG)).unwrap();
        assert!(
            config.contains("socks5h://localhost/run/muxscope-claude/git.sock"),
            "{config}"
        );
        let mode = |name: &str| {
            std::fs::metadata(target.dir.join(name))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(
            (mode(SOCKET), mode(git::SOCKET), mode(git::CONFIG)),
            (0o600, 0o600, 0o600)
        );
        // A restart keeps the gitconfig; a target without git loses it.
        stop(live, false);
        assert!(target.dir.join(git::CONFIG).exists());
        let claude_only = Target {
            git: false,
            ..target.clone()
        };
        let live = start(claude_only, &with_git, 0);
        assert!(target.dir.join(SOCKET).exists());
        assert!(!target.dir.join(git::SOCKET).exists() && !target.dir.join(git::CONFIG).exists());
        stop(live, true);
        // Git only, as for a person with their own Claude account.
        let git_only = Target {
            claude: false,
            ..target.clone()
        };
        let live = start(git_only, &with_git, 0);
        assert!(live.complete(true));
        assert!(!target.dir.join(SOCKET).exists() && target.dir.join(git::SOCKET).exists());
        stop(live, true);
        assert!(!target.dir.join(git::CONFIG).exists());
        // No git hosts configured: no git anywhere.
        let live = start(target.clone(), &shared(""), 0);
        assert!(live.git.is_none() && live.complete(false));
        assert!(!target.dir.join(git::CONFIG).exists());
        stop(live, false);
    }
}
