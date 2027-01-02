//! The worker's half of the Claude proxy: which targets it serves (each of
//! the admin's sandboxes, and each person's sandboxes once their link reports
//! them or asks), and the status the plugin reports, read by
//! `vendetta claude-proxy status`. Never a token: the plugin alone reads the
//! admin's login.
//!
//! The same targets, with what the admin shares besides the login, are the
//! tools plugin's (`src/tools`).

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use vendetta_base::logins::Login;
use vendetta_base::settings::claude::{Default, Settings};
use vendetta_protocol::LoginProvider;
use vendetta_protocol::relayed::Limit;
use vendetta_protocol::rpc::ui::{
    ClaudeDefault, ClaudeReserve, ClaudeSource, ClaudeSources, ClaudeStatus, ClaudeTargetLogin,
    ClaudeTargetState, CoordinatorProxy, LoginSetting, LoginSource, PluginState, ProxyReport,
    ProxyTargetList, ReserveState, SIGNED_OUT,
};

/// Where a sandbox sees its target's folder: what the admin shares.
pub const MOUNT: &str = "/run/vendetta-claude";
/// The folder of a target's folder the tools plugin fills, and where a
/// sandbox sees it, read-only.
pub const TOOLS_TOP: &str = "vendetta-tools";
pub const TOOLS_MOUNT: &str = "/run/vendetta-tools";
use vendetta_base::proxies::LINK;
/// The `vendetta` a sandbox's processes run, which runs the MCP bridge there.
pub(crate) const SANDBOX_BRIDGE: &str = "/usr/local/bin/vendetta";
pub const SOCKET: &str = vendetta_base::proxies::CLAUDE_SOCKET;
/// What Claude runs with in a target: its native socket mode.
pub const PLACEHOLDER: &str = "ssh-placeholder";
/// Token mode: the forwarder's loopback address inside a sandbox, and the
/// constant token Claude sends it (the socket names the target).
pub const FORWARD: &str = "127.0.0.1:47111";
pub(crate) const TOKEN_MODE_TOKEN: &str = "vendetta-proxy";

/// `vendetta claude-forward`: token mode's forwarder inside a sandbox, from
/// a loopback port to the proxy's socket, byte for byte.
pub fn forward(listen: &str, socket: &Path) -> Result<()> {
    use std::net::TcpListener;
    let address: std::net::SocketAddr = listen.parse().context("--listen is an address")?;
    anyhow::ensure!(
        address.ip().is_loopback(),
        "--listen must be a loopback address"
    );
    let listener = TcpListener::bind(address).with_context(|| format!("Listen on {listen}"))?;
    for client in listener.incoming() {
        let Ok(client) = client else { continue };
        let socket = socket.to_path_buf();
        vendetta_instance::spawn(move || {
            let Ok(upstream) = std::os::unix::net::UnixStream::connect(&socket) else {
                return;
            };
            let (Ok(mut client_read), Ok(mut upstream_write)) =
                (client.try_clone(), upstream.try_clone())
            else {
                return;
            };
            let (mut client_write, mut upstream_read) = (client, upstream);
            let up = vendetta_instance::spawn(move || {
                let _ = std::io::copy(&mut client_read, &mut upstream_write);
                let _ = upstream_write.shutdown(std::net::Shutdown::Write);
            });
            let _ = std::io::copy(&mut upstream_read, &mut client_write);
            let _ = client_write.shutdown(std::net::Shutdown::Both);
            let _ = up.join();
        });
    }
    Ok(())
}

vendetta_instance::instance_local! {
    static CONFIGURATION: vendetta_base::config::Live<Settings> = vendetta_base::config::Live::new();
}
vendetta_instance::instance_local! {
    /// What `[plugins.claude-proxy]` says: on, off, or nothing, with no table.
    static TABLE: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);
}

/// Configure from the config the worker runs with, and again on each reload.
pub fn configure(settings: &Settings, plugins: &vendetta_plugins::Plugins) {
    CONFIGURATION.set(settings.clone());
    *TABLE.lock().unwrap() = plugins
        .get(vendetta_base::proxies::CLAUDE_PLUGIN)
        .map(|plugin| plugin.enabled);
}

/// Whether this worker's own proxy has something to do: its table turns it
/// on, or the coordinator's login wants a reserve.
pub fn wanted() -> bool {
    vendetta_base::proxies::claude() || *TABLE.lock().unwrap() == Some(true)
}

fn settings() -> Settings {
    match CONFIGURATION.get() {
        Some(settings) => settings.clone(),
        // A command outside the worker reads the config itself.
        None => vendetta_base::config::load_current()
            .map(|config| config.claude)
            .unwrap_or_default(),
    }
}

/// `[claude] login` as written.
pub(crate) fn default_setting() -> Default {
    settings().login
}

/// The source a target whose entry names none takes now.
pub(crate) fn default_login() -> Login {
    match default_setting() {
        Default::Auto if vendetta_base::proxies::claude() => Login::Coordinator,
        Default::Auto | Default::Own => Login::Own,
        Default::Coordinator => Login::Coordinator,
    }
}

/// Whether `auto` would give the coordinator's `login`, which it lacks.
pub(crate) fn auto_lacks(login: LoginProvider) -> bool {
    default_setting() == Default::Auto
        && vendetta_base::proxies::claude()
        && coordinator_lacks(login)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Target {
    pub id: String,
    pub kind: &'static str,
    pub instance: Option<String>,
    pub sandbox: Option<String>,
    pub dir: PathBuf,
    /// Where the target's processes reach the sockets in `dir`: [`LINK`]
    /// in a sandbox, whose link serves them there.
    pub inside: PathBuf,
    /// Whether it gets the admin's Claude login; without it, only what is shared.
    pub claude: bool,
    /// Whether it gets the admin's Codex and Antigravity logins, from its
    /// Claude login's source: the host's own agents always, everyone else
    /// only where granted (#341).
    pub codex: bool,
    pub agy: bool,
    /// Where its Claude login comes from: this worker's proxy, or the coordinator's.
    pub login: Login,
    /// While the coordinator does not answer, this worker's own login serves it.
    pub reserve: bool,
    /// The admin's skills, MCP servers, and tools it gets, as the resolver says.
    pub shared: crate::people::sharing::reported::Set,
    /// The `vendetta` its processes run, for the MCP bridge; none for a
    /// target that takes no tools.
    pub bridge: Option<PathBuf>,
}

/// Before a sandbox runs or starts: its target folder exists (Docker would
/// make a missing bind source as root): the admin makes their own; a
/// person's is the admin's proxy's to make.
pub(crate) fn prepare_sandbox(dir: &Path, admin: bool) -> Result<()> {
    if admin {
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    } else {
        anyhow::ensure!(
            dir.is_dir(),
            "claude_unavailable: the admin's Claude proxy has not made {} yet",
            dir.display()
        );
    }
    // What the tools plugin fills is mounted whether or not it has yet.
    let tools = dir.join(TOOLS_TOP);
    std::fs::create_dir_all(&tools)?;
    std::fs::set_permissions(&tools, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(())
}

/// What a target gets from the resolver.
struct Given {
    /// The admin's Claude login.
    claude: bool,
    /// The admin's Codex and Antigravity logins (#341).
    codex: bool,
    agy: bool,
    /// Where they come from.
    login: Login,
    /// Its entry names that source, so no other stands in for it.
    pinned: bool,
    /// The skills and servers shared with it.
    shared: crate::people::sharing::reported::Set,
}

fn given(
    store: &crate::people::sharing::Store,
    target: &crate::people::sharing::To,
    default: Login,
) -> Given {
    use crate::people::sharing::What;
    let mut shared = crate::people::sharing::reported::Set::default();
    let (mut claude, mut login, mut pinned) = (false, default, false);
    let (mut codex, mut agy) = (false, false);
    for item in crate::people::sharing::resolve::resolve_in(store, target) {
        match item.what {
            What::Claude(source) => {
                // Your own projects and agents name only a source: they always have it.
                claude = !matches!(
                    target,
                    crate::people::sharing::To::Project { owner: None, .. }
                        | crate::people::sharing::To::Host
                ) || claude;
                login = source.unwrap_or(default);
                pinned = source.is_some();
            }
            What::Codex => codex = true,
            What::Agy => agy = true,
            What::Skill(name) => {
                shared.skills.insert(name);
            }
            What::Mcp(name) => {
                shared.mcp.insert(name);
            }
            What::Tool { server, tool } => {
                shared.tools.insert(format!("{server}/{tool}"));
            }
            _ => {}
        }
    }
    Given {
        claude,
        codex,
        agy,
        login,
        pinned,
        shared: crate::people::sharing::reported::shareable_now(shared),
    }
}

/// Every target: the admin's sandboxes (always the admin's Claude), and each
/// person's reported sandbox, each with what the resolver gives it.
pub fn targets(
    sandboxes: &[(String, PathBuf)],
    people: &[String],
    reported: &crate::proxies::Reported,
    store: &crate::people::sharing::Store,
    default: Login,
) -> Vec<Target> {
    crate::proxies::Proxy::Claude
        .sandbox_targets(sandboxes, people, reported)
        .into_iter()
        .map(|target| {
            let Given {
                claude,
                codex,
                agy,
                login,
                pinned,
                shared,
            } = given(store, &target.project(), default);
            let claude = target.instance.is_none() || claude;
            Target {
                claude,
                reserve: claude && login == Login::Coordinator && !pinned,
                codex,
                agy,
                id: target.id,
                kind: "sandbox",
                instance: target.instance,
                sandbox: Some(target.sandbox),
                dir: target.dir,
                inside: LINK.into(),
                login,
                shared,
                bridge: Some(SANDBOX_BRIDGE.into()),
            }
        })
        .collect()
}

/// The worker's current targets: none on a person's; an error while people or
/// sharing, which say what each gets, cannot be read.
pub fn current_targets() -> Result<Vec<Target>> {
    if vendetta_base::settings::person::is_person() {
        return Ok(Vec::new());
    }
    let state = vendetta_protocol_rt::state_directory();
    let sandboxes = crate::people::connections::sandboxes();
    let people = served_people(&state)?;
    let reported = crate::proxies::reported_sandboxes();
    let store = crate::people::sharing::store::read(&state)?;
    let default = default_login();
    let mut targets = targets(&sandboxes, &people, &reported, &store, default);
    let host = given(&store, &crate::people::sharing::To::Host, default);
    // The agents this worker starts on its own host take the
    // coordinator's logins through sockets of their own (`worker::proxies`),
    // there while joined so any one agent may (`agents::logins`); with this
    // worker's, their own Claude's login as it is.
    if host.login == Login::Coordinator || vendetta_base::proxies::joined() {
        targets.push(host_target(Some(&host)));
    }
    // The agents this worker starts on its own host: what the owner
    // picked for `host`, from the tools plugin alone.
    {
        let dir = host_tools_dir();
        targets.push(Target {
            id: HOST_TOOLS.into(),
            kind: "host",
            instance: None,
            sandbox: None,
            inside: dir.clone(),
            dir,
            claude: false,
            codex: false,
            agy: false,
            login: host.login,
            reserve: false,
            shared: host.shared,
            bridge: std::env::current_exe().ok(),
        });
    }
    Ok(targets)
}

/// The host's own agents', by what the rules give it; none while they can't be
/// read, and then no reserve, which they may forbid.
fn host_target(host: Option<&Given>) -> Target {
    let dir = vendetta_base::proxies::dir();
    Target {
        id: vendetta_base::proxies::HOST.into(),
        kind: "worker",
        instance: None,
        sandbox: None,
        inside: dir.clone(),
        dir,
        claude: true,
        codex: true,
        agy: true,
        login: Login::Coordinator,
        // Their own login pinned still leaves older agents, and ones started
        // on it by name, on the coordinator's.
        reserve: host.is_some_and(|host| !(host.pinned && host.login == Login::Coordinator)),
        shared: std::default::Default::default(),
        bridge: None,
    }
}

/// [`current_targets`] as the proxies serve them. While people or sharing
/// cannot be read, no login either may have taken away: no person's sandbox,
/// and your own with none; a joined worker's host, whose agents each pick
/// theirs, keeps its own.
pub fn served_targets() -> Vec<Target> {
    vendetta_instance::instance_local! {
        static UNREAD: crate::proxies::Unread = crate::proxies::Unread::new();
    }
    let read = UNREAD.read("Logins: sandboxes get none meanwhile", current_targets());
    read.unwrap_or_else(|| {
        let mut targets = targets(
            &crate::people::connections::sandboxes(),
            &[],
            &std::default::Default::default(),
            &std::default::Default::default(),
            default_login(),
        );
        for target in &mut targets {
            (target.claude, target.codex, target.agy) = (false, false, false);
            target.reserve = false;
        }
        if vendetta_base::proxies::joined() {
            targets.push(host_target(None));
        }
        targets
    })
}

/// The people the proxies serve: this registry's ready ones.
pub(crate) fn served_people(state: &Path) -> Result<Vec<String>> {
    Ok(crate::people::members::registry::Store::peek(state)?
        .instances
        .into_iter()
        .filter(|instance| instance.state == crate::people::members::registry::State::Ready)
        .map(|instance| instance.name)
        .collect())
}

/// The Claude proxy's targets from `login`: this worker's own plugin's, or
/// those the coordinator's serves for it. It serves the login to those that
/// get it, and makes every one's folder, which a sandbox mounts. The host's
/// agents' tools target is the tools plugin's alone. This worker's own serves
/// the coordinator's targets it stands in for too, in folders only this
/// worker reaches ([`reserve_socket`]).
pub fn targets_value(login: Login) -> ProxyTargetList {
    let served = served_targets();
    let mut targets: Vec<_> = served
        .iter()
        .filter(|target| target.kind != "host" && target.login == login)
        .map(Target::wire)
        .collect();
    if login == Login::Own && vendetta_base::proxies::claude() {
        targets.extend(served.iter().filter_map(Target::reserve_wire));
    }
    ProxyTargetList { targets }
}

/// Where this worker's own proxy serves target `id` while the coordinator does
/// not answer. Short, as a socket's path is.
pub fn reserve_socket(id: &str) -> PathBuf {
    let key = vendetta_protocol::reference::key_hash(id);
    vendetta_base::proxies::coordinator_dir()
        .join("reserve")
        .join(&key[..12])
        .join(SOCKET)
}

impl Target {
    /// As this worker's own proxy serves it in reserve: Claude's login alone.
    fn reserve_wire(&self) -> Option<vendetta_protocol::rpc::ui::ProxyTarget> {
        let dir = reserve_socket(&self.id).parent()?.to_path_buf();
        self.reserve
            .then(|| vendetta_protocol::rpc::ui::ProxyTarget {
                inside: dir.clone(),
                dir,
                codex: false,
                agy: false,
                reserve: true,
                login: Login::Own.into(),
                ..self.wire()
            })
    }

    /// As the control socket carries it.
    pub fn wire(&self) -> vendetta_protocol::rpc::ui::ProxyTarget {
        vendetta_protocol::rpc::ui::ProxyTarget {
            id: self.id.clone(),
            kind: self.kind.to_owned(),
            instance: self.instance.clone(),
            sandbox: self.sandbox.clone(),
            dir: self.dir.clone(),
            inside: self.inside.clone(),
            claude: self.claude,
            codex: self.codex,
            agy: self.agy,
            reserve: false,
            login: self.login.into(),
            shared: (&self.shared).into(),
            bridge: self.bridge.clone(),
        }
    }
}

/// The tools target of the agents this worker starts on its own host.
pub const HOST_TOOLS: &str = "agents";

/// Its folder: `<state>/tools/host`, whose `vendetta-tools/shared` their Claude loads.
pub(crate) fn host_tools_dir() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("tools/host")
}

vendetta_instance::instance_local! {
    /// This worker's own proxy's report, and the coordinator's for the targets it serves.
    static REPORT: crate::proxies::Report = crate::proxies::Report::new();
}
vendetta_instance::instance_local! {
    static COORDINATOR: crate::proxies::Report = crate::proxies::Report::new();
}

/// A report's shape, checked before it is kept: the source and the targets,
/// with nothing beside the fields the status shows.
fn valid(report: &Value) -> bool {
    crate::proxies::valid_report(
        report,
        "source",
        |source| {
            crate::proxies::only(
                source,
                &[
                    "present",
                    "expires_ms",
                    "refreshed_ms",
                    "refresh",
                    "synced",
                    "limits",
                    "account",
                    "organization",
                    "email",
                    "codex",
                    "agy",
                ],
            ) && ["codex", "agy"].iter().all(|login| {
                source[login].is_null()
                    || crate::proxies::only(
                        &source[login],
                        &["present", "expires_ms", "refreshed_ms", "refresh", "plan"],
                    )
            })
        },
        4096,
        &[
            "id",
            "kind",
            "instance",
            "sandbox",
            "state",
            "last_used_ms",
            "requests",
            "input_tokens",
            "output_tokens",
            "error",
        ],
    )
}

/// A proxy's report, this worker's own or the coordinator's, kept until
/// the next. Returns whether it changed.
/// `from` is the connection of this worker's own plugin; none is the coordinator's.
pub fn report(report: &ProxyReport, from: Option<u64>) -> Result<bool> {
    let source = &report.source;
    let report = serde_json::to_value(report)?;
    anyhow::ensure!(valid(&report), "proxy_report takes {{source, targets}}");
    let Some(from) = from else {
        keep_lacks(source);
        return Ok(COORDINATOR.keep(report));
    };
    let mut reporter = REPORTER.lock().unwrap();
    *reporter = Some(from);
    Ok(REPORT.keep(report))
}

vendetta_instance::instance_local! {
    /// The logins the coordinator lacks: it looked, and there is none. Read
    /// from [`LACKS_FILE`] first, so an agent started after a restart, before
    /// the coordinator reported again, takes the login it would have before.
    static LACKS: std::sync::Mutex<Option<std::collections::BTreeSet<LoginProvider>>> =
        std::sync::Mutex::new(None);
}

/// Where [`LACKS`] is kept, in the coordinator's directory.
pub const LACKS_FILE: &str = "lacked-logins.json";

fn with_lacks<R>(f: impl FnOnce(&mut std::collections::BTreeSet<LoginProvider>) -> R) -> R {
    let mut lacks = LACKS.lock().unwrap();
    f(lacks.get_or_insert_with(|| {
        std::fs::read(vendetta_base::proxies::coordinator_dir().join(LACKS_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }))
}

/// Keeps which logins the coordinator's `source` says it lacks. One it could
/// not tell of, or did not look for, stays as it last said.
fn keep_lacks(source: &ClaudeSource) {
    let codex = source.codex.as_ref();
    let agy = source.agy.as_ref();
    with_lacks(|lacks| {
        let before = lacks.clone();
        for (login, said) in [
            (
                LoginProvider::Claude,
                Some((source.present, &source.refresh)),
            ),
            (
                LoginProvider::Codex,
                codex.map(|one| (one.present, &one.refresh)),
            ),
            (
                LoginProvider::Google,
                agy.map(|one| (one.present, &one.refresh)),
            ),
        ] {
            match said {
                Some((true, _)) => {
                    lacks.remove(&login);
                }
                Some((false, refresh)) if refresh.as_deref() == Some(SIGNED_OUT) => {
                    lacks.insert(login);
                }
                _ => {}
            }
        }
        if *lacks == before {
            return;
        }
        let path = vendetta_base::proxies::coordinator_dir().join(LACKS_FILE);
        let written = serde_json::to_vec(lacks)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| vendetta_protocol_rt::write_private(&path, &bytes));
        if let Err(error) = written {
            eprintln!("Coordinator: keeping which logins it lacks: {error:#}");
        }
    });
}

/// Whether the coordinator has no `login`, as it last could tell.
pub fn coordinator_lacks(login: LoginProvider) -> bool {
    with_lacks(|lacks| lacks.contains(&login))
}

/// Whether the coordinator has `login` for this worker's agents; none while that
/// is unknown: it can't be reached, or its proxy has not reported yet.
pub fn coordinator_has(login: LoginProvider) -> Option<bool> {
    match coordinator_state() {
        CoordinatorProxy::Off | CoordinatorProxy::NoProxy => Some(false),
        CoordinatorProxy::Unreachable => None,
        CoordinatorProxy::Serving => COORDINATOR.heard().then(|| !coordinator_lacks(login)),
    }
}

/// A kept report, as it was given.
fn kept(report: &crate::proxies::Report) -> Option<ProxyReport> {
    report
        .get()
        .and_then(|report| serde_json::from_value(report).ok())
}

vendetta_instance::instance_local! {
    /// The connection [`REPORT`] came on.
    static REPORTER: std::sync::Mutex<Option<u64>> = std::sync::Mutex::new(None);
}

/// This worker's own plugin's connection `from` ended: its report goes with
/// it, unless a newer connection's took its place.
pub fn forget(from: u64) {
    let mut reporter = REPORTER.lock().unwrap();
    if *reporter == Some(from) {
        *reporter = None;
        REPORT.forget();
    }
}

/// The coordinator no longer runs the Claude proxy for this worker.
pub fn forget_coordinator() {
    COORDINATOR.forget();
    with_lacks(|lacks| lacks.clear());
    let _ = std::fs::remove_file(vendetta_base::proxies::coordinator_dir().join(LACKS_FILE));
}

vendetta_instance::instance_local! {
    /// The coordinator left a request waiting, though its link may be up yet.
    static AWAY: AtomicBool = AtomicBool::new(false);
}

/// Keeps whether the coordinator answers, as requests to it find.
pub fn set_away(away: bool) {
    AWAY.store(away, Ordering::Release);
}

/// This worker's own login as the coordinator's stand-in; none while there is
/// no coordinator's to stand in for.
fn reserve_state() -> Option<ReserveState> {
    if !vendetta_base::proxies::claude() {
        return None;
    }
    if *TABLE.lock().unwrap() == Some(false) {
        return Some(ReserveState::Off);
    }
    let Some(report) = kept(&REPORT) else {
        return Some(ReserveState::Starting);
    };
    let source = report.source;
    let lapsed = (source.expires_ms).is_some_and(|at| at <= vendetta_protocol::now_ms_i64() as u64);
    Some(match (source.present, lapsed, source.refresh.as_deref()) {
        (false, ..) => ReserveState::Missing,
        (true, true, Some("failed")) => ReserveState::Expired,
        (true, true, _) => ReserveState::Starting,
        (true, false, _) if coordinator_state() == CoordinatorProxy::Unreachable => {
            ReserveState::InUse
        }
        (true, false, _) => ReserveState::Ready,
    })
}

/// The limits, as its proxy last heard them, of the Claude login that serves
/// target `id` now, taken from `login`; a window past its reset is left out.
pub fn limits(id: &str, login: Login) -> Vec<Limit> {
    let stood_in = || {
        reserve_state() == Some(ReserveState::InUse)
            && current_targets().is_ok_and(|targets| {
                (targets.iter()).any(|target| target.id == id && target.reserve)
            })
    };
    let report = match login {
        Login::Coordinator if !stood_in() => &COORDINATOR,
        _ => &REPORT,
    };
    let now = vendetta_protocol::now_ms_i64();
    let mut limits = kept(report).map_or_else(Vec::new, |report| report.source.limits);
    limits.retain(|limit| limit.resets_at_ms.is_none_or(|at| at > now));
    limits
}

/// Puts [`limits`] in an `agent_info` that sandbox `name` of the owner's
/// answered: its agent runs on a login only its host's proxies hear of.
pub(crate) fn state_limits(name: &str, info: &mut Value) {
    let provider = info["provider"].as_str().unwrap_or_default();
    if !vendetta_agents::agents::logins::claude_alone(provider) {
        return;
    }
    let id = vendetta_protocol::sandbox_target(name);
    let target = current_targets()
        .unwrap_or_default()
        .into_iter()
        .find(|target| target.claude && target.id == id);
    if let Some(target) = target {
        info["limits"] = serde_json::json!(limits(&id, target.login));
    }
}

/// Whether this computer's own Claude login can serve others, as its own
/// proxy last said of it.
pub fn own_login_usable() -> bool {
    kept(&REPORT).is_some_and(|report| {
        let source = report.source;
        let lapsed =
            (source.expires_ms).is_some_and(|at| at <= vendetta_protocol::now_ms_i64() as u64);
        source.present && !(lapsed && source.refresh.as_deref() == Some("failed"))
    })
}

/// Whether this worker's own login can take the coordinator's requests now.
pub fn reserve_ready() -> bool {
    matches!(
        reserve_state(),
        Some(ReserveState::Ready | ReserveState::InUse)
    )
}

/// What to do for a reserve, on the computer it is missing on.
const SIGN_IN: &str = "On this computer, run claude, then /login.";

/// Why this computer has no login to go on with, and what to do.
pub fn reserve_missing() -> Option<String> {
    let text = match reserve_state()? {
        ReserveState::Missing => "This computer has no Claude login of its own to go on with.",
        ReserveState::Expired => "This computer's own Claude login has expired.",
        _ => return None,
    };
    Some(format!("{text} {SIGN_IN}"))
}

/// Said of a reserve this host's own agents don't get.
const NOT_THE_HOSTS: &str =
    "This computer's own agents don't use it: they keep to the coordinator's login.";

/// `targets` are the ones now, to say when the host's agents are left out.
fn reserve(targets: &[Target]) -> Option<ClaudeReserve> {
    Some(described(reserve_state()?, targets))
}

fn described(state: ReserveState, targets: &[Target]) -> ClaudeReserve {
    let stops = "Claude here stops while the coordinator does not answer.";
    let (label, mut text) = match state {
        ReserveState::Off => (
            "Off",
            format!("{stops} [plugins.claude-proxy] is turned off on this computer."),
        ),
        ReserveState::Starting => ("Starting", "Being made ready.".into()),
        ReserveState::Missing => (
            "Missing",
            format!("This computer has no Claude login of its own. {stops} {SIGN_IN}"),
        ),
        ReserveState::Expired => (
            "Expired",
            format!("This computer's own Claude login could not be renewed. {stops} {SIGN_IN}"),
        ),
        ReserveState::Ready => (
            "Ready",
            "This computer's own login takes over while the coordinator does not answer.".into(),
        ),
        ReserveState::InUse => (
            "In use",
            "The coordinator does not answer: Claude here runs on this computer's own login."
                .into(),
        ),
    };
    if matches!(state, ReserveState::Ready | ReserveState::InUse)
        && (targets.iter())
            .any(|target| target.id == vendetta_base::proxies::HOST && !target.reserve)
    {
        text = format!("{text} {NOT_THE_HOSTS}");
    }
    ClaudeReserve {
        state,
        label: label.into(),
        text,
    }
}

/// The coordinator's side now: `serving`, `unreachable` (joined, its link
/// down), `no_proxy` (it runs none), or `off` (not joined).
fn coordinator_state() -> CoordinatorProxy {
    if !vendetta_base::proxies::joined() {
        CoordinatorProxy::Off
    } else if AWAY.load(Ordering::Acquire)
        || vendetta_base::link::link().is_none_or(|link| link.closed())
    {
        CoordinatorProxy::Unreachable
    } else if !vendetta_base::proxies::claude() {
        CoordinatorProxy::NoProxy
    } else {
        CoordinatorProxy::Serving
    }
}

/// Whether a target with `login` gets served now: this worker's proxy
/// running, or the coordinator's serving.
pub fn available(login: Login) -> bool {
    match login {
        Login::Own => REPORT.get().is_some(),
        Login::Coordinator => {
            coordinator_state() == CoordinatorProxy::Serving && COORDINATOR.get().is_some()
        }
    }
}

/// Whether either side's proxy serves a Claude login for this worker.
pub fn running() -> bool {
    available(Login::Own) || available(Login::Coordinator)
}

/// Why a target with `login` is not served now, if it is not.
fn unserved(login: Login, coordinator: CoordinatorProxy) -> Option<&'static str> {
    match login {
        Login::Own if REPORT.get().is_none() => {
            Some("This worker's Claude proxy is not running: add [plugins.claude-proxy]")
        }
        Login::Coordinator => match coordinator {
            CoordinatorProxy::Off => Some("Not joined to a coordinator"),
            CoordinatorProxy::Unreachable => Some("The coordinator is unreachable"),
            CoordinatorProxy::NoProxy => Some("The coordinator runs no Claude proxy"),
            CoordinatorProxy::Serving => None,
        },
        Login::Own => None,
    }
}

/// `claude_login`: the worker's default source, each side's login, and
/// every target that takes Claude with where its login comes from and its
/// state and use, from that side's report. Never a token.
pub fn status_answer() -> ClaudeStatus {
    let own = kept(&REPORT);
    let coordinator_state = coordinator_state();
    let coordinator = kept(&COORDINATOR).filter(|_| vendetta_base::proxies::claude());
    let listed = current_targets().unwrap_or_default();
    let reserve = reserve(&listed);
    let standing_in = (reserve.as_ref()).is_some_and(|one| one.state == ReserveState::InUse);
    let falls_back = crate::proxies::falls_back(LoginProvider::Claude);
    let mut targets = Vec::new();
    // Joined, this worker's own agents on their own login: no proxy, but a row.
    if coordinator_state != CoordinatorProxy::Off
        && (falls_back
            || !listed
                .iter()
                .any(|target| target.id == vendetta_base::proxies::HOST))
        && !vendetta_base::settings::person::is_person()
    {
        targets.push(ClaudeTargetLogin {
            state: ClaudeTargetState {
                id: vendetta_base::proxies::HOST.into(),
                kind: "worker".into(),
                state: "ready".into(),
                ..std::default::Default::default()
            },
            login: LoginSource::Own,
            detail: Some("Their own Claude login on this host".into()),
        });
    }
    for target in listed
        .iter()
        .filter(|target| target.claude && target.kind != "host")
        .filter(|target| !(falls_back && target.id == vendetta_base::proxies::HOST))
    {
        let stands_in = standing_in && target.reserve;
        let report = match target.login {
            Login::Own => own.as_ref(),
            Login::Coordinator if stands_in => own.as_ref(),
            Login::Coordinator => coordinator.as_ref(),
        };
        let reported = report.and_then(|report| {
            report
                .targets
                .iter()
                .find(|row| row.id == target.id)
                .cloned()
        });
        let why = unserved(target.login, coordinator_state).filter(|_| !stands_in);
        // One its side serves comes once that side reports it.
        let mut row = match (reported, why) {
            (Some(row), _) => row,
            (None, Some(_)) => ClaudeTargetState {
                id: target.id.clone(),
                kind: target.kind.into(),
                instance: target.instance.clone(),
                sandbox: target.sandbox.clone(),
                ..std::default::Default::default()
            },
            (None, None) => continue,
        };
        if let Some(why) = why {
            row.state = "unavailable".into();
            row.error = Some(why.into());
        }
        targets.push(ClaudeTargetLogin {
            state: row,
            login: target.login.into(),
            detail: stands_in.then(|| "On this computer's own login meanwhile".into()),
        });
    }
    let own_serves = (listed.iter()).any(|target| target.claude && target.login == Login::Own);
    let plugin = if own.is_some() || coordinator.is_some() {
        PluginState::Running
    } else {
        PluginState::Unavailable
    };
    let source = |report: &Option<ProxyReport>| report.as_ref().map(|report| report.source.clone());
    ClaudeStatus {
        plugin,
        default: ClaudeDefault {
            setting: match default_setting() {
                Default::Auto => LoginSetting::Auto,
                Default::Own => LoginSetting::Own,
                Default::Coordinator => LoginSetting::Coordinator,
            },
            login: default_login().into(),
        },
        coordinator: coordinator_state,
        // A reserve alone is not what serves here.
        source: if own.is_some() && (coordinator.is_none() || own_serves) {
            source(&own)
        } else {
            source(&coordinator)
        },
        sources: ClaudeSources {
            own: source(&own),
            coordinator: source(&coordinator),
        },
        reserve,
        targets,
    }
}

/// [`status_answer`] as JSON, for the worker's own readers.
pub fn status() -> Value {
    serde_json::to_value(status_answer()).unwrap_or_default()
}

/// Where omp's Anthropic requests go while it takes a proxied login: a host
/// that resolves nowhere, which Vendetta's omp extension sends to the socket
/// (`plugins/harness-omp/integrations/omp.ts`), so without it they fail.
pub(crate) const OMP_CLAUDE_ORIGIN: &str = "http://claude.vendetta.invalid";

/// The variable naming that socket to the extension.
pub(crate) const OMP_CLAUDE_SOCKET: &str = "VENDETTA_ANTHROPIC_UNIX_SOCKET";

/// The key the extension gives omp in the login's place (`claudePlaceholder`),
/// which the proxy drops.
pub(crate) const OMP_PLACEHOLDER: &str = "sk-ant-oat01-vendetta-placeholder";

/// The variables that give `provider` the Claude login behind `socket`:
/// Claude's socket mode with a placeholder token; for omp, its base URL and
/// the socket its extension routes it to as well, Claude's own kept so a
/// `claude` omp runs takes the same login (omp reads none of them). None
/// holds a credential.
pub fn claude_login_environment(provider: &str, socket: &Path) -> Vec<String> {
    let base = match provider {
        "claude" => "http://localhost",
        "omp" => OMP_CLAUDE_ORIGIN,
        _ => return Vec::new(),
    };
    let mut environment = vec![
        format!("ANTHROPIC_UNIX_SOCKET={}", socket.display()),
        format!("ANTHROPIC_BASE_URL={base}"),
        format!("CLAUDE_CODE_OAUTH_TOKEN={}", PLACEHOLDER),
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1".into(),
    ];
    if provider == "omp" {
        environment.push(format!("{OMP_CLAUDE_SOCKET}={}", socket.display()));
    }
    environment
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    #[test]
    fn targets_cover_sandboxes_and_peoples_reported_sandboxes() {
        let sandboxes = vec![(
            "groceries".to_owned(),
            PathBuf::from("/s/sandboxes/groceries"),
        )];
        let mut store = crate::people::sharing::Store::default();
        for (to, what) in [("person:ana", "claude"), ("project:eve/x", "skill:notes")] {
            store.add(crate::people::sharing::Entry::parse(to, what).unwrap());
        }
        let people = vec!["ana".to_owned(), "eve".to_owned()];
        let mut reported = std::collections::BTreeMap::new();
        reported.insert("ana".to_owned(), vec!["shop".to_owned()]);
        reported.insert("eve".to_owned(), vec!["x".to_owned(), "y".to_owned()]);
        // Not in this registry: none.
        reported.insert("bo".to_owned(), vec!["lab".to_owned()]);
        let targets = targets(&sandboxes, &people, &reported, &store, Login::Own);
        let ids: Vec<_> = targets
            .iter()
            .map(|t| (t.id.as_str(), t.inside.display().to_string(), t.claude))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("sandbox:groceries", LINK.into(), true),
                ("instance:ana/sandbox:shop", LINK.into(), true),
                // No Claude for Eve: her folders come all the same, without it.
                ("instance:eve/sandbox:x", LINK.into(), false),
                ("instance:eve/sandbox:y", LINK.into(), false),
            ]
        );
        assert_eq!(targets[0].dir, Path::new("/s/sandboxes/groceries/claude"));
        assert!(
            targets[1]
                .dir
                .ends_with("vendetta/people/ana/targets/sandboxes/shop"),
            "{}",
            targets[1].dir.display()
        );
    }

    #[test]
    fn each_target_takes_its_named_source_else_the_default() {
        let sandboxes = vec![
            (
                "groceries".to_owned(),
                PathBuf::from("/s/sandboxes/groceries"),
            ),
            ("garden".to_owned(), PathBuf::from("/s/sandboxes/garden")),
        ];
        let mut store = crate::people::sharing::Store::default();
        for (to, what) in [
            ("project:groceries", "claude@coordinator"),
            ("person:ana", "claude@own"),
            ("person:eve", "claude"),
        ] {
            store.add(crate::people::sharing::Entry::parse(to, what).unwrap());
        }
        let people = vec!["ana".to_owned(), "eve".to_owned()];
        let mut reported = std::collections::BTreeMap::new();
        reported.insert("ana".to_owned(), vec!["shop".to_owned()]);
        reported.insert("eve".to_owned(), vec!["x".to_owned()]);
        let sources: Vec<_> = targets(&sandboxes, &people, &reported, &store, Login::Coordinator)
            .into_iter()
            .map(|target| (target.id, target.claude, target.login))
            .collect();
        assert_eq!(
            sources,
            [
                ("sandbox:groceries".into(), true, Login::Coordinator),
                ("sandbox:garden".into(), true, Login::Coordinator),
                ("instance:ana/sandbox:shop".into(), true, Login::Own),
                ("instance:eve/sandbox:x".into(), true, Login::Coordinator),
            ]
        );
        let own: Vec<_> = targets(&sandboxes, &people, &reported, &store, Login::Own)
            .into_iter()
            .map(|target| target.login)
            .collect();
        assert_eq!(
            own,
            [Login::Coordinator, Login::Own, Login::Own, Login::Own]
        );
    }

    #[test]
    fn the_reserve_serves_only_who_gets_the_owners_login_and_pins_no_other() {
        let mut store = crate::people::sharing::Store::default();
        for (to, what) in [
            ("project:pinned", "claude@coordinator"),
            ("person:ana", "claude"),
            ("person:eve", "claude@coordinator"),
            ("person:bo", "skill:notes"),
            ("person:kim", "claude@own"),
        ] {
            store.add(crate::people::sharing::Entry::parse(to, what).unwrap());
        }
        let sandboxes =
            ["pinned", "garden"].map(|name| (name.to_owned(), PathBuf::from("/s").join(name)));
        let people = ["ana", "eve", "bo", "kim"].map(str::to_owned);
        let reported = (people.iter())
            .map(|person| (person.clone(), vec!["shop".to_owned()]))
            .collect();
        let mut served = targets(&sandboxes, &people, &reported, &store, Login::Coordinator);
        let host = |store: &_| {
            let host = given(store, &crate::people::sharing::To::Host, Login::Coordinator);
            host_target(Some(&host))
        };
        served.push(host(&store));
        let reserved: Vec<_> = served.iter().filter_map(Target::reserve_wire).collect();
        let ids: Vec<_> = reserved.iter().map(|target| target.id.as_str()).collect();
        assert_eq!(ids, ["sandbox:garden", "instance:ana/sandbox:shop", "host"]);
        for target in &reserved {
            assert!(target.reserve && target.claude && !target.codex && !target.agy);
            assert_eq!(target.dir.join(SOCKET), reserve_socket(&target.id));
            assert!(served.iter().all(|other| other.dir != target.dir));
        }
        assert_eq!(reserved[1].instance.as_deref(), Some("ana"));
        // The host's agents too, once its rule names the coordinator's login;
        // naming their own leaves those on the coordinator's a reserve.
        let ready = |target: Target| described(ReserveState::Ready, &[target]).text;
        let mut own = store.clone();
        own.add(crate::people::sharing::Entry::parse("host", "claude@own").unwrap());
        assert!(host(&own).reserve_wire().is_some());
        assert!(!ready(host(&own)).contains(NOT_THE_HOSTS));
        store.add(crate::people::sharing::Entry::parse("host", "claude@coordinator").unwrap());
        assert!(host(&store).reserve_wire().is_none());
        assert!(ready(host(&store)).contains(NOT_THE_HOSTS));
    }

    #[test]
    fn with_unreadable_rules_the_hosts_agents_get_no_reserve() {
        let host = host_target(None);
        assert!(host.claude, "its agents keep the coordinator's");
        assert!(host.reserve_wire().is_none());
    }

    #[test]
    fn an_ending_session_takes_only_its_own_report() {
        vendetta_instance::Instance::new("reports").run(|| {
            let report = ProxyReport {
                source: vendetta_protocol::rpc::ui::ClaudeSource::default(),
                targets: Vec::new(),
            };
            super::report(&report, Some(1)).unwrap();
            super::report(&report, Some(2)).unwrap();
            forget(1);
            assert!(kept(&REPORT).is_some());
            forget(2);
            assert!(kept(&REPORT).is_none());
        });
    }

    #[test]
    fn reports_are_kept_only_in_their_shape_and_never_carry_more() {
        let good = json!({"source": {"present": true, "expires_ms": 5, "refreshed_ms": null, "refresh": null, "limits": [], "account": "a", "organization": "b", "email": "c"},
                          "targets": [{"id": "sandbox:m", "kind": "sandbox", "instance": null, "sandbox": "m",
                                       "state": "ready", "last_used_ms": null, "requests": 0,
                                       "input_tokens": 0, "output_tokens": 0, "error": null}]});
        assert!(valid(&good));
        let mut extra = good.clone();
        extra["source"]["token"] = json!("x");
        assert!(!valid(&extra));
        let mut extra = good.clone();
        extra["targets"][0]["authorization"] = json!("x");
        assert!(!valid(&extra));
        assert!(!valid(&json!({"source": {}, "targets": [], "more": 1})));
    }
}
