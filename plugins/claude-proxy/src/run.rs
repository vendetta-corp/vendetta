//! One Unix socket per target, which the worker names. Claude on the other
//! end sends no credential (its native socket mode); the socket, mounted
//! into that target alone, names it. Requests on the allow list get the admin's
//! current OAuth token and go to the API, streamed back. Only the admin's own
//! Claude refreshes the login (one minimal `claude -p` request), never this plugin.
//! The admin's git login is the `git-proxy` plugin's.
//!
//! Two plugins run it ([`Serving`]): `claude-proxy` for this computer's own
//! targets, and `shared-logins` for the fleet's.
use crate::{
    agy, codex, forward,
    limits::{Heard, PlanLimits},
    listen::{
        Handler, Inode, Limits, Listener, REFUSED_FOR, Slots, Spot, listen, listen_existing,
        quiet_error, remove_stale, stop_listener, stop_listener_handover,
    },
    login_proxy, token,
};

use crate::status;

use anyhow::{Context, Result};
use clap::{CommandFactory, FromArgMatches, Parser};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    os::{
        fd::AsRawFd,
        unix::{fs::PermissionsExt, net::UnixListener},
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_handover as handover;
use vendetta_plugin_rt::plugin_table;
use vendetta_protocol::{Event, Topic};
use vendetta_protocol_rt::{Client, Heartbeat, handover_ack, stop_at_once, terminating_standby};

const CLAUDE_LIMITS: Limits = Limits {
    per_target: 32,
    per_person: 96,
    in_all: 256,
};
/// Lending to the fleet, each target may be a whole worker: its host's agents and
/// all its sandboxes (docs/dev/coordinator-proxies.md).
const FLEET_LIMITS: Limits = Limits {
    per_target: 128,
    per_person: 128,
    in_all: 512,
};
const SOCKET: &str = "claude.sock";
/// The Codex login's socket, beside Claude's for each target that takes it (#298).
const CODEX_SOCKET: &str = "codex.sock";
const AGY_SOCKET: &str = "agy.sock";
/// Targets are read again on the worker's events (`claude_proxy`, a sandbox's
/// or a person's change), and this often besides; `VENDETTA_TEST_PROXY_RESYNC_MS`
/// in a test.
const RESYNC: Duration = Duration::from_secs(10);
/// The refresh-ahead check.
const CHECK: Duration = Duration::from_secs(30);
/// How often the targets' counts and states go to the worker, when they changed;
/// `VENDETTA_TEST_PROXY_REPORT_MS` in a test.
const REPORT: Duration = Duration::from_secs(2);
/// A target used within this long keeps the login refreshed ahead.
const IN_USE: u64 = 2 * 3600 * 1000;
const ACTIVE: u64 = 2 * 60 * 1000;
/// Maximum time a draining proxy stays alive before closing remaining connections;
/// `VENDETTA_TEST_PROXY_DRAIN_MS` in a test.
const DRAIN: Duration = Duration::from_secs(600);

/// Which plugin runs this.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Serving {
    /// `claude-proxy`: this computer's own logins, for its own targets.
    Own,
    /// `shared-logins`: this computer's logins, lent to the fleet's targets.
    Fleet,
}

impl Serving {
    const fn plugin(self) -> &'static str {
        match self {
            Self::Own => "claude-proxy",
            Self::Fleet => "shared-logins",
        }
    }

    fn fleet(self) -> bool {
        self == Self::Fleet
    }

    const fn heartbeat(self) -> &'static str {
        match self {
            Self::Own => "Claude proxy",
            Self::Fleet => "Shared logins",
        }
    }
}

#[derive(Parser)]
#[command(
    name = "vendetta-claude-proxy",
    bin_name = "vendetta claude-proxy",
    version,
    about = "The admin's Claude login for sandboxes and instances; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// The tmux socket `vendetta` was given; unused.
    #[arg(long, global = true, hide = true)]
    socket: Option<String>,
    /// The tmux client `vendetta` was given; unused.
    #[arg(long, global = true, hide = true)]
    client: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(clap::Subcommand)]
enum Command {
    /// The login's expiry and refresh, and each target's state and use; never a token.
    Status {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
}

/// Your Claude login, and your Codex and Antigravity logins, for your sandboxes and people's, the tokens kept on your side.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    /// Your Claude's credentials file, which holds the login; by default, on a Mac, the
    /// login keychain too, where Claude signed in at the desktop keeps it.
    #[schemars(extend("default" = "~/.claude/.credentials.json"))]
    credentials: Option<PathBuf>,
    /// Your Claude, run as one minimal `claude -p` request to refresh the login;
    /// by default `claude` on `PATH`, else `~/.local/bin/claude`.
    claude: Option<PathBuf>,
    /// The Claude API's address; `http://` only to loopback, for tests.
    #[schemars(extend("default" = "https://api.anthropic.com"))]
    upstream: Option<String>,
    /// Your Codex login.
    #[schemars(extend("default" = "~/.codex/auth.json"))]
    codex_auth: Option<PathBuf>,
    /// Your Codex, run as `codex app-server` to refresh the login; by default
    /// `codex` on `PATH`.
    codex: Option<PathBuf>,
    /// ChatGPT's address, for Codex; `http://` only to loopback, for tests.
    #[schemars(extend("default" = "https://chatgpt.com"))]
    codex_upstream: Option<String>,
    /// Your Antigravity login: `keyring`, or agy's token file. By default the
    /// keyring when `secret-tool` is on `PATH`, falling back to
    /// `~/.gemini/antigravity-cli/antigravity-oauth-token`.
    agy_auth: Option<PathBuf>,
    /// Your agy, run as `agy usage --json` to refresh the login; by default `agy`
    /// on `PATH`, else `~/.local/bin/agy`.
    agy: Option<PathBuf>,
    /// Cloud Code's address, for Antigravity; `http://` only to loopback, for tests.
    #[schemars(extend("default" = "https://daily-cloudcode-pa.googleapis.com"))]
    agy_upstream: Option<String>,
    /// Google's user info address, for Antigravity; `http://` only to loopback, for tests.
    #[schemars(extend("default" = "https://www.googleapis.com"))]
    agy_userinfo_upstream: Option<String>,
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
    on_path("claude", path).unwrap_or_else(|| home.join(".local/bin/claude"))
}

/// `name` on `PATH`, an executable file.
fn on_path(name: &str, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    path.into_iter()
        .flat_map(std::env::split_paths)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(name))
        .find(|candidate| {
            std::fs::metadata(candidate)
                .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
        })
}

/// One target as the worker names it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Target {
    id: String,
    kind: String,
    instance: Option<String>,
    sandbox: Option<String>,
    dir: PathBuf,
    /// `dir` as the target's own processes see it: the mount in a sandbox.
    inside: PathBuf,
    /// Whether it gets the Claude login.
    claude: bool,
    /// Whether it gets the Codex and Antigravity logins beside it (#341).
    #[serde(default)]
    codex: bool,
    #[serde(default)]
    agy: bool,
    /// It takes the coordinator's login, and this one while that does not
    /// answer: its worker hands its connections over then.
    #[serde(default)]
    reserve: bool,
}

impl Target {
    fn same_sockets(&self, other: &Target) -> bool {
        self == other
    }

    fn spot(&self) -> Spot {
        Spot {
            id: self.id.clone(),
            dir: self.dir.clone(),
            inside: self.inside.clone(),
            // SAFETY: getuid has no failure mode.
            uid: unsafe { libc::getuid() },
            owner: self.instance.clone().unwrap_or_default(),
            handed: self.reserve,
        }
    }
}

type Adopted = BTreeMap<(String, String), PausedSocket>;

#[derive(Serialize, Deserialize)]
struct HandoverSocket {
    target: String,
    socket: String,
    path: PathBuf,
    inode: Inode,
}

#[derive(Default, Serialize, Deserialize)]
struct HandoverMeta {
    sockets: Vec<HandoverSocket>,
    last_used: BTreeMap<String, u64>,
}

struct Live {
    target: Target,
    claude: Option<Listener>,
    codex: Option<Listener>,
    agy: Option<Listener>,
    stats: Arc<forward::Stats>,
    error: Option<String>,
}

impl Live {
    /// Whether every socket it should have is served, and still there.
    fn complete(&self) -> bool {
        let served = |wanted: bool, listener: &Option<Listener>| {
            !wanted || listener.as_ref().is_some_and(Listener::present)
        };
        served(self.target.claude, &self.claude)
            && served(self.target.codex, &self.codex)
            && served(self.target.agy, &self.agy)
    }

    fn refused_ms(&self) -> u64 {
        self.claude
            .as_ref()
            .map_or(0, |listener| listener.refused_ms.load(Ordering::Relaxed))
    }
}

struct Shared {
    serving: Serving,
    upstream: vendetta_socket_proxy::http::Upstream,
    login: Arc<token::Login>,
    policy: Arc<crate::policy::Policy>,
    limits: Arc<PlanLimits>,
    slots: Arc<Slots>,
    codex_upstream: vendetta_socket_proxy::http::Upstream,
    codex: Arc<codex::login::Login>,
    agy: Arc<agy::Agy>,
    draining: Arc<AtomicBool>,
}

fn listen_socket(
    target: &Target,
    socket: &str,
    adopted: &mut Adopted,
    slots: &Arc<Slots>,
    busy: Option<&'static str>,
    handler: Handler,
) -> Result<Listener> {
    let expected = target.dir.join(socket);
    if let Some(item) = adopted.remove(&(target.id.clone(), socket.to_owned())) {
        if item.path == expected {
            let bound = (item.unix, item.inode);
            return listen_existing(bound, &target.spot(), socket, slots, busy, handler);
        }
        item.close();
    }
    listen(&target.spot(), socket, slots, busy, handler)
}

fn start(target: Target, shared: &Arc<Shared>, last_used: u64, adopted: &mut Adopted) -> Live {
    let stats = Arc::new(forward::Stats::default());
    stats.last_used_ms.store(last_used, Ordering::Relaxed);
    let mut live = Live {
        target: target.clone(),
        claude: None,
        codex: None,
        agy: None,
        stats,
        error: None,
    };
    let mut errors = Vec::new();
    if target.claude {
        let (upstream, login, policy, limits, stats, draining, id) = (
            shared.upstream.clone(),
            shared.login.clone(),
            shared.policy.clone(),
            shared.limits.clone(),
            live.stats.clone(),
            shared.draining.clone(),
            target.id.clone(),
        );
        let reserve = target.reserve;
        let single = reserve || shared.serving.fleet();
        let handler: Handler = Arc::new(move |stream| {
            let context = forward::Connection {
                id: id.clone(),
                head_idle: forward::HEAD_IDLE,
                head_deadline: forward::HEAD_DEADLINE,
                upstream: upstream.clone(),
                login: login.clone(),
                stats: stats.clone(),
                policy: policy.clone(),
                limits: limits.clone(),
                draining: draining.clone(),
                single,
                reserve,
            };
            if let Err(error) = forward::serve(stream, &context) {
                quiet_error(&context.id, &error);
            }
        });
        let busy = r#"{"type":"error","error":{"type":"overloaded_error","message":"Vendetta's Claude proxy has too many connections"}}"#;
        match listen_socket(&target, SOCKET, adopted, &shared.slots, Some(busy), handler) {
            Ok(listener) => live.claude = Some(listener),
            Err(error) => errors.push(format!("{error:#}")),
        }
    } else {
        remove_stale(&target.dir, SOCKET);
    }
    // Codex's and agy's logins, from the same source as Claude's (#298,
    // #299), only to the targets granted them (#341).
    {
        let codex = Arc::new(codex::Codex {
            upstream: shared.codex_upstream.clone(),
            login: shared.codex.clone(),
        });
        let served = [
            target
                .codex
                .then(|| serve_login(&target, shared, adopted, CODEX_SOCKET, codex, &live.stats)),
            target.agy.then(|| {
                serve_login(
                    &target,
                    shared,
                    adopted,
                    AGY_SOCKET,
                    shared.agy.clone(),
                    &live.stats,
                )
            }),
        ];
        let [codex, agy] = served;
        for (socket, served, slot) in [
            (CODEX_SOCKET, codex, &mut live.codex),
            (AGY_SOCKET, agy, &mut live.agy),
        ] {
            match served {
                None => remove_stale(&target.dir, socket),
                Some(Ok(listener)) => *slot = Some(listener),
                Some(Err(error)) => errors.push(format!("{error:#}")),
            }
        }
    }
    if !(target.claude || target.codex || target.agy) {
        // Its folder all the same: a sandbox mounts it.
        if let Err(error) = crate::listen::make_folder(&target.dir) {
            errors.push(format!("{error:#}"));
        }
    }
    if !errors.is_empty() {
        let text = errors.join("; ");
        eprintln!("vendetta-claude-proxy: {}: {text}", target.id);
        live.error = Some(text);
    }
    live
}

/// A login served beside Claude's on `socket` of `target`, by `service`.
fn serve_login<S: login_proxy::Service + Send + Sync + 'static>(
    target: &Target,
    shared: &Arc<Shared>,
    adopted: &mut Adopted,
    socket: &'static str,
    service: Arc<S>,
    stats: &Arc<forward::Stats>,
) -> Result<Listener> {
    let (stats, draining, id) = (stats.clone(), shared.draining.clone(), target.id.clone());
    let handler: Handler = Arc::new(move |stream| {
        let context = login_proxy::Connection {
            id: id.clone(),
            head_idle: forward::HEAD_IDLE,
            head_deadline: forward::HEAD_DEADLINE,
            stats: stats.clone(),
            draining: draining.clone(),
        };
        if let Err(error) = login_proxy::serve(stream, &context, service.as_ref()) {
            quiet_error(&context.id, &error);
        }
    });
    listen_socket(
        target,
        socket,
        adopted,
        &shared.slots,
        Some(S::BUSY),
        handler,
    )
}

/// Stops a target's socket.
fn stop(live: Live) {
    let reserve = live.target.reserve.then_some(live.target.dir);
    for listener in [live.claude, live.codex, live.agy].into_iter().flatten() {
        stop_listener(listener);
    }
    // Its folder is this plugin's alone.
    if let Some(dir) = reserve {
        let _ = std::fs::remove_dir(dir);
    }
}

fn handover_path(serving: Serving) -> PathBuf {
    handover::login_proxy_socket(serving.plugin())
}

fn load_handover(serving: Serving) -> (Adopted, BTreeMap<String, u64>) {
    let mut adopted = Adopted::new();
    let loaded = match handover::connect_handover(&handover_path(serving)) {
        Ok(Some(loaded)) => loaded,
        Ok(None) => return (adopted, BTreeMap::new()),
        Err(error) => {
            eprintln!("vendetta-claude-proxy: handover: {error:#}");
            return (adopted, BTreeMap::new());
        }
    };
    let (meta, fds) = loaded;
    let Ok(parsed) = serde_json::from_slice::<HandoverMeta>(&meta) else {
        return (adopted, BTreeMap::new());
    };
    for (entry, fd) in parsed.sockets.into_iter().zip(fds) {
        let item = PausedSocket {
            target: entry.target,
            socket: entry.socket,
            path: entry.path,
            inode: entry.inode,
            unix: UnixListener::from(fd),
        };
        if item.stands() {
            adopted.insert((item.target.clone(), item.socket.clone()), item);
        }
    }
    (adopted, parsed.last_used)
}

fn wait_drain(slots: &Slots, deadline: Instant) {
    while slots.held().0 > 0 && Instant::now() < deadline && !stop_at_once().load(Ordering::Acquire)
    {
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// A socket accepted on by nobody now: between two proxies, or two waits of one.
struct PausedSocket {
    target: String,
    socket: String,
    path: PathBuf,
    inode: Inode,
    unix: UnixListener,
}

impl PausedSocket {
    /// Whether its path still leads to it.
    fn stands(&self) -> bool {
        self.inode.is_some() && handover::socket_inode(&self.path) == self.inode
    }

    fn close(self) {
        handover::remove_socket_if_inode(&self.path, self.inode);
    }
}

/// Stops accepting on every target's sockets and keeps them for a successor,
/// then sets `draining`: once it is set, nothing more is accepted here.
fn pause_targets(
    targets: BTreeMap<String, Live>,
    last_used: &mut BTreeMap<String, u64>,
    draining: &AtomicBool,
) -> (Vec<(Target, u64)>, Vec<PausedSocket>) {
    for (id, live) in &targets {
        let used = live.stats.last_used_ms.load(Ordering::Relaxed);
        if used > 0 {
            last_used.insert(id.clone(), used);
        }
        for listener in [&live.claude, &live.codex, &live.agy].into_iter().flatten() {
            listener.signals.hand_over();
        }
    }
    let mut target_info = Vec::with_capacity(targets.len());
    let mut paused = Vec::new();
    for (id, live) in targets {
        let used = last_used.get(&id).copied().unwrap_or(0);
        target_info.push((live.target, used));
        for (socket, maybe) in [
            (SOCKET, live.claude),
            (CODEX_SOCKET, live.codex),
            (AGY_SOCKET, live.agy),
        ] {
            let Some(listener) = maybe else {
                continue;
            };
            let path = listener.path.clone();
            let inode = listener.inode;
            let (unix, _, _) = stop_listener_handover(listener);
            if let Some(unix) = unix {
                paused.push(PausedSocket {
                    target: id.clone(),
                    socket: socket.to_owned(),
                    path,
                    inode,
                    unix,
                });
            }
        }
    }
    draining.store(true, Ordering::Release);
    (target_info, paused)
}

fn finish_drain(paused: Vec<PausedSocket>, slots: &Slots, acked: bool) {
    for item in paused {
        item.close();
    }
    if slots.held().0 > 0 {
        if !acked {
            handover_ack();
        }
        let deadline = Instant::now() + crate::timer("PROXY_DRAIN", DRAIN);
        wait_drain(slots, deadline);
    }
}

fn build_handover_payload(
    paused: &[PausedSocket],
    last_used: &BTreeMap<String, u64>,
) -> (Vec<u8>, Vec<std::os::fd::RawFd>) {
    let mut meta = HandoverMeta {
        sockets: Vec::with_capacity(paused.len()),
        last_used: last_used.clone(),
    };
    let mut raw_fds = Vec::with_capacity(paused.len());
    for item in paused {
        meta.sockets.push(HandoverSocket {
            target: item.target.clone(),
            socket: item.socket.clone(),
            path: item.path.clone(),
            inode: item.inode,
        });
        raw_fds.push(item.unix.as_raw_fd());
    }
    (serde_json::to_vec(&meta).unwrap_or_default(), raw_fds)
}

fn drain_and_handover(
    targets: BTreeMap<String, Live>,
    mut last_used: BTreeMap<String, u64>,
    shared: &Arc<Shared>,
    standby: bool,
) {
    let (mut target_info, mut paused) = pause_targets(targets, &mut last_used, &shared.draining);
    if standby || paused.is_empty() {
        finish_drain(paused, &shared.slots, false);
        return;
    }
    let path = handover_path(shared.serving);
    let Ok(handover_listener) = handover::bind_handover(&path) else {
        finish_drain(paused, &shared.slots, false);
        return;
    };
    let handover_inode = handover::socket_inode(&path);
    let _ = handover_listener.set_nonblocking(true);
    handover_ack();

    let (meta_bytes, raw_fds) = build_handover_payload(&paused, &last_used);
    let mut handed_over = handover::try_serve_handover(
        &handover_listener,
        &meta_bytes,
        &raw_fds,
        handover::grace(),
        Some(stop_at_once()),
    )
    .unwrap_or(false);

    while !handed_over && !stop_at_once().load(Ordering::Acquire) {
        // An intentional stop with no replacement removes the handover socket;
        // otherwise keep serving until a late/restarted successor connects.
        if handover_inode.is_none() || handover::socket_inode(&path) != handover_inode {
            break;
        }
        let mut resume_adopted = Adopted::new();
        for item in std::mem::take(&mut paused) {
            if item.stands() {
                resume_adopted.insert((item.target.clone(), item.socket.clone()), item);
            }
        }
        if resume_adopted.is_empty() {
            break;
        }
        let mut active = BTreeMap::new();
        // We are accepting new requests again until a late successor connects.
        shared.draining.store(false, Ordering::Release);
        for (mut target, used) in std::mem::take(&mut target_info) {
            // What was bound at a path meanwhile stays: another serves it.
            let stands =
                |socket: &str| resume_adopted.contains_key(&(target.id.clone(), socket.to_owned()));
            let [claude, codex, agy] = [SOCKET, CODEX_SOCKET, AGY_SOCKET].map(stands);
            target.claude &= claude;
            target.codex &= codex;
            target.agy &= agy;
            let live = start(target, shared, used, &mut resume_adopted);
            if live.claude.is_some() || live.codex.is_some() || live.agy.is_some() {
                active.insert(live.target.id.clone(), live);
            }
        }
        resume_adopted.clear();
        if active.is_empty() {
            shared.draining.store(true, Ordering::Release);
            break;
        }
        let accepted = loop {
            if stop_at_once().load(Ordering::Acquire)
                || !active.values().any(Live::complete)
                || handover::socket_inode(&path) != handover_inode
            {
                break None;
            }
            match handover_listener.accept() {
                Ok((stream, _)) => {
                    if vendetta_protocol_rt::process::peer(&stream)
                        .is_ok_and(|(_, uid)| uid == vendetta_protocol_rt::process::uid())
                    {
                        break Some(stream);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => break None,
            }
        };
        let (next_info, next_paused) = pause_targets(active, &mut last_used, &shared.draining);
        target_info = next_info;
        paused = next_paused;
        if let Some(stream) = accepted {
            let (meta_bytes, raw_fds) = build_handover_payload(&paused, &last_used);
            if handover::send_to_peer(&stream, &meta_bytes, &raw_fds) {
                handed_over = true;
            }
        } else {
            break;
        }
    }

    handover::remove_socket_if_inode(&path, handover_inode);
    if !handed_over {
        for item in paused {
            item.close();
        }
    }
    let deadline = Instant::now() + crate::timer("PROXY_DRAIN", DRAIN);
    wait_drain(&shared.slots, deadline);
}

fn state_of(live: &Live, now: u64) -> &'static str {
    let refused = live.refused_ms();
    if live.error.is_some() {
        "error"
    } else if !live.complete() {
        "waiting"
    } else if refused > 0 && refused + REFUSED_FOR > now {
        "refused"
    } else if live.stats.last_used_ms.load(Ordering::Relaxed) + ACTIVE > now {
        "active"
    } else {
        "ready"
    }
}

/// A login's `refresh` in the report.
fn said(refresh: Option<token::Refresh>, signed_out: bool) -> Option<&'static str> {
    if signed_out {
        return Some(vendetta_protocol::rpc::ui::SIGNED_OUT);
    }
    refresh.map(token::Refresh::name)
}

fn report(
    targets: &BTreeMap<String, Live>,
    login: &token::Login,
    limits: &PlanLimits,
    codex: &codex::login::Login,
    agy: &agy::login::Login,
) -> Value {
    let now = token::now_ms();
    let (token, refresh, refreshed) = login.status();
    let refresh = said(refresh, token.is_none() && login.signed_out());
    // Codex's and agy's logins are read only while a target gets them.
    let beside = |gets: fn(&Target) -> bool| targets.values().any(|live| gets(&live.target));
    let codex = beside(|target| target.codex).then(|| {
        let (token, refresh, refreshed) = codex.status();
        let refresh = said(refresh, token.is_none() && codex.signed_out());
        json!({
            "present": token.is_some(),
            "expires_ms": token.as_ref().and_then(|token| token.expires_ms),
            "refreshed_ms": refreshed,
            "refresh": refresh,
            "plan": token.as_ref().map(|token| token.plan.clone()).filter(|plan| !plan.is_empty()),
        })
    });
    let agy = beside(|target| target.agy).then(|| {
        let (token, refresh, refreshed) = agy.status();
        let refresh = said(refresh, token.is_none() && agy.signed_out());
        json!({
            "present": token.is_some(),
            "expires_ms": token.as_ref().and_then(|token| token.expires_ms),
            "refreshed_ms": refreshed,
            "refresh": refresh,
        })
    });
    let [account, organization] = limits.marks();
    json!({
        "source": {
            "present": token.is_some(),
            "expires_ms": token.as_ref().and_then(|token| token.expires_ms),
            "refreshed_ms": refreshed,
            "refresh": refresh,
            // The login synced through the coordinator (#39): off, holder, or follower.
            "synced": match login.synced() {
                token::Synced::Off => "off",
                token::Synced::Holder => "holder",
                token::Synced::Follower(_) => "follower",
            },
            // The plan's limits as its answers last stated them.
            "limits": limits.all(),
            "account": account,
            "organization": organization,
            "email": login.email(),
            // The Codex and Antigravity logins (#298, #299), served beside it: never a token.
            "codex": codex,
            "agy": agy,
        },
        "targets": targets.values().map(|live| {
            let used = live.stats.last_used_ms.load(Ordering::Relaxed);
            json!({
                "id": live.target.id,
                "kind": live.target.kind,
                "instance": live.target.instance,
                "sandbox": live.target.sandbox,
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

/// What is kept across restarts.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Kept {
    /// Per target id.
    last_used_ms: BTreeMap<String, u64>,
    limits: Heard,
}

fn kept_file(serving: Serving) -> PathBuf {
    vendetta_protocol_rt::state_directory().join(format!("{}.json", serving.plugin()))
}

fn read_kept(serving: Serving) -> Kept {
    std::fs::read(kept_file(serving))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

fn write_kept(
    serving: Serving,
    targets: &BTreeMap<String, Live>,
    limits: &PlanLimits,
) -> Result<()> {
    let map: BTreeMap<&str, u64> = targets
        .iter()
        .filter_map(|(id, live)| {
            let used = live.stats.last_used_ms.load(Ordering::Relaxed);
            (used > 0).then_some((id.as_str(), used))
        })
        .collect();
    let path = kept_file(serving);
    let temporary = path.with_extension("json.tmp");
    std::fs::write(
        &temporary,
        json!({"last_used_ms": map, "limits": limits.heard()}).to_string(),
    )?;
    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(&temporary, &path)?;
    Ok(())
}

/// How often the proxy asks the worker of a synced `claude` credential:
/// each ask keeps `refresh:claude` wanted, which a lease not asked about
/// for 3 s gives up.
const SYNC: Duration = Duration::from_secs(1);

/// Asks the worker whether the owner synced the `claude` credential: off,
/// nothing changes; the `refresh:claude` holder refreshes from its own file
/// and pushes each successful refresh back, sealed by the worker; any other
/// worker serves the synced token and never refreshes. The token crosses
/// only this worker's control socket, never a log or a file.
fn follow_sync(client: &Client, login: &token::Login) {
    let has_login = login.file_token().is_some();
    let Ok(answer) = client.call("claude_sync", json!({"has_login": has_login})) else {
        return;
    };
    let synced = if answer["synced"] != true {
        token::Synced::Off
    } else if answer["holder"] == true {
        token::Synced::Holder
    } else {
        let token = answer["token"]["access"]
            .as_str()
            .map(|access| token::Token {
                access: access.to_owned(),
                expires_ms: answer["token"]["expires_ms"].as_u64(),
            });
        token::Synced::Follower(token)
    };
    login.set_synced(synced);
    if let Some(token) = login.to_push()
        && let Err(error) = client.call(
            "claude_push",
            json!({"access": token.access, "expires_ms": token.expires_ms}),
        )
    {
        eprintln!("vendetta-claude-proxy: pushing the refreshed login: {error:#}");
    }
}

/// The binary of `serving`'s plugin.
pub fn main(serving: Serving) {
    let binary = match serving {
        Serving::Own => "vendetta-claude-proxy",
        Serving::Fleet => "vendetta-shared-logins",
    };
    vendetta_protocol_rt::run_main(binary, || run(serving));
}

fn run(serving: Serving) -> Result<()> {
    let plugin = serving.plugin();
    let mut command = Cli::command();
    if serving == Serving::Fleet {
        command = command
            .name("vendetta-shared-logins")
            .bin_name("vendetta-shared-logins");
    }
    let cli = Cli::from_arg_matches(&command.get_matches())?;
    if let Some(Command::Status { json }) = cli.command {
        return status::command(json);
    }
    vendetta_protocol_rt::supervise()?;
    vendetta_protocol_rt::raise_open_files();
    let config = plugin_table::<Settings>(cli.config.as_deref(), plugin)?;
    let person = config.person;
    let settings = config.settings.unwrap_or_default();
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    let client = Arc::new(Client::from_env(plugin)?);
    let heartbeat = Heartbeat::new(serving.heartbeat(), Duration::from_secs(120));
    if person {
        return vendetta_protocol_rt::idle(
            &client,
            &heartbeat,
            "vendetta-claude-proxy: people use the admin's proxy; idle",
        );
    }
    let upstream = vendetta_socket_proxy::http::Upstream::parse(
        settings
            .upstream
            .as_deref()
            .unwrap_or("https://api.anthropic.com"),
    )
    .context(format!("plugins.{plugin}.upstream"))?;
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
    // Another credentials file is another login, not the one in the keychain.
    let keychain = match settings.credentials {
        Some(_) => None,
        None => token::Keychain::here(),
    };
    let login = Arc::new(
        token::Login::new(credentials.clone(), claude, Some(&home)).with_keychain(keychain),
    );
    let codex_upstream = vendetta_socket_proxy::http::Upstream::parse(
        settings
            .codex_upstream
            .as_deref()
            .unwrap_or("https://chatgpt.com"),
    )
    .context(format!("plugins.{plugin}.codex_upstream"))?;
    let codex_login = Arc::new(codex::login::Login::new(
        expand(
            settings
                .codex_auth
                .as_deref()
                .unwrap_or(Path::new("~/.codex/auth.json")),
            &home,
        ),
        match settings.codex.as_deref() {
            Some(codex) => expand(codex, &home),
            None => on_path("codex", std::env::var_os("PATH").as_deref())
                .unwrap_or_else(|| PathBuf::from("codex")),
        },
        Some(&home),
    ));
    let path = std::env::var_os("PATH");
    let agy_file = home.join(agy::login::TOKEN_FILE);
    let agy_source = match settings.agy_auth.as_deref() {
        Some(auth) if auth == Path::new("keyring") => agy::login::Source::Keyring(
            on_path("secret-tool", path.as_deref()).unwrap_or_else(|| "secret-tool".into()),
        ),
        Some(file) => agy::login::Source::File(expand(file, &home)),
        None => match on_path("secret-tool", path.as_deref()) {
            Some(secret_tool) => agy::login::Source::Either(secret_tool, agy_file),
            None => agy::login::Source::File(agy_file),
        },
    };
    let agy_login = Arc::new(agy::login::Login::new(
        agy_source,
        match settings.agy.as_deref() {
            Some(agy) => expand(agy, &home),
            None => on_path("agy", path.as_deref()).unwrap_or_else(|| home.join(".local/bin/agy")),
        },
    ));
    let agy_upstream = |setting: Option<&str>, default: &str, name: &str| {
        vendetta_socket_proxy::http::Upstream::parse(setting.unwrap_or(default))
            .with_context(|| format!("plugins.{plugin}.{name}"))
    };
    let agy_service = Arc::new(agy::Agy {
        cloud_code: agy_upstream(
            settings.agy_upstream.as_deref(),
            "https://daily-cloudcode-pa.googleapis.com",
            "agy_upstream",
        )?,
        userinfo: agy_upstream(
            settings.agy_userinfo_upstream.as_deref(),
            "https://www.googleapis.com",
            "agy_userinfo_upstream",
        )?,
        login: agy_login.clone(),
    });
    // One that has nothing to lend ends, so the grant goes to a computer that has. A
    // synced login counts, and one that couldn't be read now isn't taken for none.
    if serving.fleet() {
        follow_sync(&client, &login);
    }
    if serving.fleet()
        && login.status().0.is_none()
        && login.signed_out()
        && codex_login.status().0.is_none()
        && agy_login.status().0.is_none()
    {
        anyhow::bail!(
            "this computer has no login to lend: sign in to Claude, Codex or Antigravity on it"
        );
    }
    let kept = read_kept(serving);
    let shared = Arc::new(Shared {
        serving,
        upstream,
        login: login.clone(),
        policy: Arc::new(crate::policy::Policy::saved_in(
            vendetta_protocol_rt::state_directory().join(format!("{plugin}-policy.json")),
        )),
        limits: Arc::new(PlanLimits::new(kept.limits)),
        codex_upstream,
        codex: codex_login.clone(),
        agy: agy_service,
        slots: Slots::new(if serving.fleet() {
            FLEET_LIMITS
        } else {
            CLAUDE_LIMITS
        }),
        draining: Arc::new(AtomicBool::new(false)),
    });
    client.subscribe(&[Topic::Proxy, Topic::Sandboxes, Topic::People])?;
    client.call("report_health", json!({"state": "running"}))?;
    let mut targets: BTreeMap<String, Live> = BTreeMap::new();
    let mut lost = std::collections::BTreeSet::new();
    let (mut adopted, handed_used) = load_handover(serving);
    let mut last_used = kept.last_used_ms;
    for (id, ms) in handed_used {
        last_used
            .entry(id)
            .and_modify(|current| *current = (*current).max(ms))
            .or_insert(ms);
    }
    let resync = crate::timer("PROXY_RESYNC", RESYNC);
    let mut synced = Instant::now() - resync;
    let mut checked = Instant::now();
    let mut reported = String::new();
    let mut saved = String::new();
    // The first report goes at once, and again whenever the targets change.
    let report_every = crate::timer("PROXY_REPORT", REPORT);
    let mut report_at = Instant::now() - report_every;
    let sync_every = crate::timer("CLAUDE_SYNC", SYNC);
    let mut sync_at = Instant::now() - sync_every;
    while heartbeat.running(&client)? {
        let event = client.next_event(Duration::from_millis(500))?;
        if let Some(Event::UiCall { .. } | Event::UiWanted { .. }) = &event {
            continue;
        }
        if event.is_some() || synced.elapsed() >= resync {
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
                        || !live.complete()
                })
                .map(|(id, _)| id.clone())
                .collect();
            // A target whose socket vanished is served again only once the folder
            // holding its own is there (a sandbox being removed has none).
            lost.retain(|id| wanted.contains_key(id));
            lost.extend(gone.iter().filter(|id| wanted.contains_key(*id)).cloned());
            for id in gone {
                if let Some(live) = targets.remove(&id) {
                    last_used.insert(id.clone(), live.stats.last_used_ms.load(Ordering::Relaxed));
                    stop(live);
                }
            }
            if targets.keys().ne(wanted.keys()) {
                report_at = Instant::now() - report_every;
            }
            for (id, target) in wanted {
                if lost.contains(&id) && !crate::listen::serve_again(&target.dir) {
                    continue;
                }
                lost.remove(&id);
                match targets.entry(id) {
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        let used = last_used.get(entry.key()).copied().unwrap_or(0);
                        entry.insert(start(target, &shared, used, &mut adopted));
                    }
                    // New picks, same sockets.
                    std::collections::btree_map::Entry::Occupied(mut entry) => {
                        entry.get_mut().target = target;
                    }
                }
            }
            for item in std::mem::take(&mut adopted).into_values() {
                item.close();
            }
        }
        // The login synced through the coordinator, when the owner synced it (#39).
        if sync_at.elapsed() >= sync_every {
            sync_at = Instant::now();
            follow_sync(&client, &login);
        }
        if checked.elapsed() >= CHECK {
            checked = Instant::now();
            let now = token::now_ms();
            if targets
                .values()
                .any(|live| live.stats.last_used_ms.load(Ordering::Relaxed) + IN_USE > now)
            {
                login.refresh_ahead();
                codex_login.refresh_ahead(IN_USE);
                agy_login.refresh_ahead(IN_USE);
            }
            if targets.values().any(|live| live.target.reserve) {
                login.keep_ready();
            }
        }
        if report_at.elapsed() >= report_every {
            report_at = Instant::now();
            if let Some(account) = login.account() {
                shared
                    .limits
                    .belong_to(account, vendetta_protocol::now_ms_i64());
            }
            let value = report(&targets, &login, &shared.limits, &codex_login, &agy_login);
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
                if let Err(error) = write_kept(serving, &targets, &shared.limits) {
                    eprintln!("vendetta-claude-proxy: keep last use: {error:#}");
                }
                saved = key;
            }
        }
    }
    let standby = terminating_standby();
    drop(heartbeat);
    drop(client);
    let _ = write_kept(serving, &targets, &shared.limits);
    drain_and_handover(std::mem::take(&mut targets), last_used, &shared, standby);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listen::{admitted, bind};
    use std::{os::unix::net::UnixStream, sync::atomic::AtomicUsize};

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("claude-proxy");
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("shared-logins");
    }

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
        // Someone else, such as the admin's sandboxes, still gets in.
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
            id: "sandbox:m".into(),
            kind: "sandbox".into(),
            instance: None,
            sandbox: Some("m".into()),
            dir: directory.path().join("sandboxes/m/claude"),
            inside: "/run/vendetta-claude".into(),
            claude: true,
            codex: false,
            agy: false,
            reserve: false,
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
            dir: directory.path().join("people/ana/targets/sandboxes/shop"),
            ..target
        };
        let _listener = bind(&theirs.spot(), SOCKET).unwrap();
        assert_eq!(mode(&theirs.dir), 0o700);
        assert_eq!(mode(&theirs.dir.join(SOCKET)), 0o600);
        assert_eq!(theirs.spot().owner, "ana");
    }

    #[test]
    fn a_target_gets_its_socket_only_with_the_claude_login() {
        let directory = tempfile::tempdir().unwrap();
        let shared = Arc::new(Shared {
            upstream: vendetta_socket_proxy::http::Upstream::parse("http://127.0.0.1:1").unwrap(),
            login: Arc::new(token::Login::new(
                "/nonexistent".into(),
                "/bin/false".into(),
                None,
            )),
            policy: Arc::default(),
            limits: Arc::default(),
            slots: Slots::new(CLAUDE_LIMITS),
            codex_upstream: vendetta_socket_proxy::http::Upstream::parse("http://127.0.0.1:1")
                .unwrap(),
            codex: Arc::new(codex::login::Login::new(
                "/nonexistent".into(),
                "/bin/false".into(),
                None,
            )),
            agy: Arc::new(agy::Agy {
                cloud_code: vendetta_socket_proxy::http::Upstream::parse("http://127.0.0.1:1")
                    .unwrap(),
                userinfo: vendetta_socket_proxy::http::Upstream::parse("http://127.0.0.1:1")
                    .unwrap(),
                login: Arc::new(agy::login::Login::new(
                    agy::login::Source::File("/nonexistent".into()),
                    "/bin/false".into(),
                )),
            }),
            serving: Serving::Own,
            draining: Arc::new(AtomicBool::new(false)),
        });
        let target = Target {
            id: "sandbox:m".into(),
            kind: "sandbox".into(),
            instance: None,
            sandbox: Some("m".into()),
            dir: directory.path().join("m"),
            inside: "/run/vendetta-claude".into(),
            claude: true,
            codex: true,
            agy: true,
            reserve: false,
        };
        let mut adopted = Adopted::new();
        let live = start(target.clone(), &shared, 0, &mut adopted);
        assert!(live.error.is_none() && live.complete(), "{:?}", live.error);
        // The Codex and Antigravity logins beside it (#298, #299).
        assert!(target.dir.join(CODEX_SOCKET).exists() && target.dir.join(AGY_SOCKET).exists());
        let mode = std::fs::metadata(target.dir.join(SOCKET))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        // No git of any kind: that is the git proxy's.
        assert!(!target.dir.join("git.sock").exists() && !target.dir.join("gitconfig").exists());
        // Its folder removed and made again, as a sandbox project removed and remade by its
        // name: no longer complete, so the next sync serves it again.
        std::fs::remove_dir_all(&target.dir).unwrap();
        std::fs::create_dir(&target.dir).unwrap();
        assert!(!live.complete());
        stop(live);
        // Claude's login alone, as a person shared Claude gets it (#341).
        let claude_only = Target {
            codex: false,
            agy: false,
            ..target.clone()
        };
        let live = start(claude_only, &shared, 0, &mut adopted);
        assert!(live.complete() && live.codex.is_none() && live.agy.is_none());
        assert!(target.dir.join(SOCKET).exists());
        assert!(!target.dir.join(CODEX_SOCKET).exists() && !target.dir.join(AGY_SOCKET).exists());
        stop(live);
        // A person with their own Claude and something shared: no socket.
        let shared_only = Target {
            claude: false,
            codex: false,
            agy: false,
            ..target.clone()
        };
        let live = start(shared_only, &shared, 0, &mut adopted);
        assert!(
            live.complete() && live.claude.is_none() && live.codex.is_none() && live.agy.is_none()
        );
        for socket in [SOCKET, CODEX_SOCKET, AGY_SOCKET] {
            assert!(!target.dir.join(socket).exists(), "{socket}");
        }
        assert_eq!(state_of(&live, token::now_ms()), "ready");
        stop(live);
        // Codex granted without Claude: its socket alone (#341).
        let codex_only = Target {
            claude: false,
            agy: false,
            ..target.clone()
        };
        let live = start(codex_only, &shared, 0, &mut adopted);
        assert!(live.complete() && live.claude.is_none() && live.codex.is_some());
        assert!(!target.dir.join(SOCKET).exists() && target.dir.join(CODEX_SOCKET).exists());
        stop(live);
    }

    fn test_shared() -> Arc<Shared> {
        Arc::new(Shared {
            upstream: vendetta_socket_proxy::http::Upstream::parse("http://127.0.0.1:1").unwrap(),
            login: Arc::new(token::Login::new(
                "/nonexistent".into(),
                "/bin/false".into(),
                None,
            )),
            policy: Arc::default(),
            limits: Arc::default(),
            slots: Slots::new(CLAUDE_LIMITS),
            codex_upstream: vendetta_socket_proxy::http::Upstream::parse("http://127.0.0.1:1")
                .unwrap(),
            codex: Arc::new(codex::login::Login::new(
                "/nonexistent".into(),
                "/bin/false".into(),
                None,
            )),
            agy: Arc::new(agy::Agy {
                cloud_code: vendetta_socket_proxy::http::Upstream::parse("http://127.0.0.1:1")
                    .unwrap(),
                userinfo: vendetta_socket_proxy::http::Upstream::parse("http://127.0.0.1:1")
                    .unwrap(),
                login: Arc::new(agy::login::Login::new(
                    agy::login::Source::File("/nonexistent".into()),
                    "/bin/false".into(),
                )),
            }),
            serving: Serving::Own,
            draining: Arc::new(AtomicBool::new(true)),
        })
    }

    /// With no successor in time, what this proxy serves on meanwhile
    /// is what is still its own.
    #[test]
    fn a_socket_the_worker_bound_stays_when_no_successor_comes() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        // SAFETY: set before this test starts any thread.
        unsafe {
            std::env::set_var("XDG_STATE_HOME", &state);
            std::env::set_var("VENDETTA_TEST_HANDOVER_MS", "50");
            std::env::remove_var(vendetta_protocol::SOCKET_ENV);
        }
        let shared = test_shared();
        let [moved, kept] = ["moved", "kept"].map(|id| Target {
            id: id.into(),
            kind: "sandbox".into(),
            instance: None,
            sandbox: Some(id.into()),
            dir: directory.path().join(id),
            inside: "/run/vendetta-claude".into(),
            claude: true,
            codex: false,
            agy: false,
            reserve: false,
        });
        let targets = [&moved, &kept].map(|target| {
            let live = start(target.clone(), &shared, 0, &mut Adopted::new());
            (target.id.clone(), live)
        });
        let (_workers, theirs) = bind(&moved.spot(), SOCKET).unwrap();
        let resumed = shared.draining.clone();
        let proxy = std::thread::spawn(move || {
            drain_and_handover(targets.into(), BTreeMap::new(), &shared, false);
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        // Serving again, after the grace.
        while resumed.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline, "it never served again");
            std::thread::sleep(Duration::from_millis(5));
        }
        let (meta, fds) = loop {
            if let Ok(Some(loaded)) = handover::connect_handover(&handover_path(Serving::Own)) {
                break loaded;
            }
            assert!(Instant::now() < deadline, "no handover");
            std::thread::sleep(Duration::from_millis(5));
        };
        proxy.join().unwrap();
        let meta: HandoverMeta = serde_json::from_slice(&meta).unwrap();
        let handed: Vec<_> = meta.sockets.iter().map(|it| it.target.as_str()).collect();
        assert_eq!((handed, fds.len()), (vec!["kept"], 1));
        assert_eq!(handover::socket_inode(&moved.dir.join(SOCKET)), theirs);
    }

    /// The worker binds `claude.sock` itself once the target's login is the
    /// coordinator's, maybe before this proxy, restarting, lets go of it.
    #[test]
    fn a_socket_the_worker_bound_stays_when_this_proxy_restarts() {
        let directory = tempfile::tempdir().unwrap();
        let shared = test_shared();
        let target = Target {
            id: "host".into(),
            kind: "host".into(),
            instance: None,
            sandbox: None,
            dir: directory.path().join("host"),
            inside: "/run/vendetta-claude".into(),
            claude: true,
            codex: false,
            agy: false,
            reserve: false,
        };
        let live = start(target.clone(), &shared, 0, &mut Adopted::new());
        let _workers = bind(&target.spot(), SOCKET).unwrap();
        let targets = BTreeMap::from([(target.id.clone(), live)]);
        let (_, paused) = pause_targets(targets, &mut BTreeMap::new(), &shared.draining);
        assert_eq!(paused.len(), 1);
        assert!(
            !paused[0].stands(),
            "nor does the next proxy take it for its own"
        );
        finish_drain(paused, &shared.slots, true);
        UnixStream::connect(target.dir.join(SOCKET)).unwrap();
    }

    #[test]
    fn drain_and_handover_stops_after_grace_when_handover_socket_is_removed() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let shared = test_shared();
        let target = Target {
            id: "host".into(),
            kind: "host".into(),
            instance: None,
            sandbox: None,
            dir: directory.path().join("host"),
            inside: "/run/vendetta-claude".into(),
            claude: true,
            codex: false,
            agy: false,
            reserve: false,
        };
        let mut adopted = Adopted::new();
        let live = start(target.clone(), &shared, 0, &mut adopted);
        assert!(live.complete());
        let mut targets = BTreeMap::new();
        targets.insert(target.id.clone(), live);
        unsafe {
            std::env::set_var("XDG_STATE_HOME", &state);
            std::env::set_var("VENDETTA_TEST_HANDOVER_MS", "50");
        }
        let handover_sock = handover_path(Serving::Own);
        let remover = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if handover_sock.exists() {
                    let _ = std::fs::remove_file(&handover_sock);
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let started = Instant::now();
        drain_and_handover(targets, BTreeMap::new(), &shared, false);
        remover.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(!target.dir.join(SOCKET).exists());
    }

    #[test]
    fn drain_and_handover_keeps_serving_past_grace_when_worker_is_absent_until_handover() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let shared = test_shared();
        let target = Target {
            id: "host".into(),
            kind: "host".into(),
            instance: None,
            sandbox: None,
            dir: directory.path().join("host"),
            inside: "/run/vendetta-claude".into(),
            claude: true,
            codex: false,
            agy: false,
            reserve: false,
        };
        let mut adopted = Adopted::new();
        let live = start(target.clone(), &shared, 0, &mut adopted);
        assert!(live.complete());
        let mut targets = BTreeMap::new();
        targets.insert(target.id.clone(), live);
        unsafe {
            std::env::set_var("XDG_STATE_HOME", &state);
            std::env::set_var("VENDETTA_TEST_HANDOVER_MS", "50");
            std::env::remove_var(vendetta_protocol::SOCKET_ENV);
        }
        let handle = std::thread::spawn(move || {
            drain_and_handover(targets, BTreeMap::new(), &shared, false);
        });
        // sleep-ok: checks the proxy is still serving past the 50 ms grace
        std::thread::sleep(Duration::from_millis(150));
        assert!(
            !handle.is_finished(),
            "proxy exited while worker was absent"
        );
        let (_meta, fds) = handover::connect_handover(&handover_path(Serving::Own))
            .unwrap()
            .expect("handover payload");
        assert_eq!(fds.len(), 1);
        drop(fds);
        handle.join().unwrap();
    }

    #[test]
    fn drain_and_handover_completes_normal_handover_within_grace() {
        let directory = tempfile::tempdir().unwrap();
        let state = directory.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let shared = test_shared();
        let target = Target {
            id: "host".into(),
            kind: "host".into(),
            instance: None,
            sandbox: None,
            dir: directory.path().join("host"),
            inside: "/run/vendetta-claude".into(),
            claude: true,
            codex: false,
            agy: false,
            reserve: false,
        };
        let mut adopted = Adopted::new();
        let live = start(target.clone(), &shared, 0, &mut adopted);
        assert!(live.complete());
        let mut targets = BTreeMap::new();
        targets.insert(target.id.clone(), live);
        unsafe {
            std::env::set_var("XDG_STATE_HOME", &state);
            std::env::set_var("VENDETTA_TEST_HANDOVER_MS", "2000");
        }
        let handle = std::thread::spawn(move || {
            drain_and_handover(targets, BTreeMap::new(), &shared, false);
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        let (_meta, fds) = loop {
            if let Ok(Some(loaded)) = handover::connect_handover(&handover_path(Serving::Own)) {
                break loaded;
            }
            assert!(Instant::now() < deadline, "handover socket never appeared");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(fds.len(), 1);
        drop(fds);
        handle.join().unwrap();
    }
}
