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
use std::path::{Path, PathBuf};
use vendetta_base::logins::Login;
use vendetta_base::settings::claude::{Default, Settings};
use vendetta_protocol::rpc::ui::{
    ClaudeDefault, ClaudeSources, ClaudeStatus, ClaudeTargetLogin, ClaudeTargetState,
    CoordinatorProxy, LoginSetting, LoginSource, PluginState, ProxyReport, ProxyTargetList,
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

/// Configure from the config the worker runs with, and again on each reload.
pub fn configure(settings: &Settings) {
    CONFIGURATION.set(settings.clone());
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
    let (mut claude, mut login) = (false, default);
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
                shared,
            } = given(store, &target.project(), default);
            Target {
                claude: target.instance.is_none() || claude,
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
    let Given {
        login: host_login,
        shared: host_shared,
        ..
    } = given(&store, &crate::people::sharing::To::Host, default);
    // The agents this worker starts on its own host take the
    // coordinator's logins through sockets of their own (`worker::proxies`),
    // there while joined so any one agent may (`agents::logins`); with this
    // worker's, their own Claude's login as it is.
    if host_login == Login::Coordinator || vendetta_base::proxies::joined() {
        targets.push(host_target());
    }
    // The agents this worker starts on its own host: what the owner
    // picked for `host`, from the tools plugin alone.
    {
        let dir = host_tools_dir();
        let shared = host_shared;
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
            login: host_login,
            shared,
            bridge: std::env::current_exe().ok(),
        });
    }
    Ok(targets)
}

fn host_target() -> Target {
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
        }
        if vendetta_base::proxies::joined() {
            targets.push(host_target());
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
/// agents' tools target is the tools plugin's alone.
pub fn targets_value(login: Login) -> ProxyTargetList {
    let targets = served_targets()
        .iter()
        .filter(|target| target.kind != "host" && target.login == login)
        .map(Target::wire)
        .collect();
    ProxyTargetList { targets }
}

impl Target {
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
            login: self.login.into(),
            shared: (&self.shared).into(),
            bridge: self.bridge.clone(),
        }
    }
}

/// Whether any target takes this worker's own proxy: else, joined, its
/// plugin waits while the coordinator's serves them all. Read at most every
/// couple of seconds, as the supervisor asks often; the last answer while
/// they cannot be read.
pub fn own_targets() -> bool {
    vendetta_instance::instance_local! {
        static LAST: std::sync::Mutex<Option<(std::time::Instant, bool)>> = std::sync::Mutex::new(None);
    }
    let mut last = LAST.lock().unwrap();
    if let Some((at, own)) = *last
        && at.elapsed() < std::time::Duration::from_secs(2)
    {
        return own;
    }
    let own = any_own(current_targets(), last.map(|(_, own)| own));
    *last = Some((std::time::Instant::now(), own));
    own
}

fn any_own(targets: Result<Vec<Target>>, last: Option<bool>) -> bool {
    match targets {
        Ok(targets) => targets
            .iter()
            .any(|target| target.kind != "host" && target.login == Login::Own),
        Err(_) => last.unwrap_or(false),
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
pub fn report(report: &ProxyReport, coordinator: bool) -> Result<bool> {
    let report = serde_json::to_value(report)?;
    anyhow::ensure!(valid(&report), "proxy_report takes {{source, targets}}");
    if coordinator && let Err(error) = keep_logins(&report["source"]) {
        eprintln!("Coordinator: keeping which logins it has: {error:#}");
    }
    Ok(if coordinator { &COORDINATOR } else { &REPORT }.keep(report))
}

/// Which logins the coordinator last said it has, `{claude, codex, google}`,
/// each a bool, kept across relinks and restarts as what it runs is
/// (`proxies::told`): a worker just started knows them before its link is up.
pub const LOGINS_FILE: &str = "proxy-logins.json";

type Has = std::collections::BTreeMap<vendetta_protocol::LoginProvider, bool>;

fn logins_file() -> PathBuf {
    vendetta_base::proxies::coordinator_dir().join(LOGINS_FILE)
}

/// Keeps what the report's `source` says of each login: its Codex and Google
/// ones are null until a target gets them, which says nothing.
fn keep_logins(source: &Value) -> Result<()> {
    use vendetta_protocol::LoginProvider::{Claude, Codex, Google};
    let said = [
        (Claude, source),
        (Codex, &source["codex"]),
        (Google, &source["agy"]),
    ];
    let known = read_logins();
    let mut has = known.clone();
    has.extend(
        said.into_iter()
            .filter_map(|(login, said)| Some((login, said["present"].as_bool()?))),
    );
    if has == known {
        return Ok(());
    }
    vendetta_protocol_rt::write_private(&logins_file(), &serde_json::to_vec(&has)?)
}

fn read_logins() -> Has {
    std::fs::read(logins_file())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Whether the coordinator has `login`, as its proxy last said; none before
/// it did, and while it runs no proxy for this worker.
pub fn coordinator_has(login: vendetta_protocol::LoginProvider) -> Option<bool> {
    vendetta_base::proxies::claude()
        .then(read_logins)?
        .get(&login)
        .copied()
}

/// A kept report, as it was given.
fn kept(report: &crate::proxies::Report) -> Option<ProxyReport> {
    report
        .get()
        .and_then(|report| serde_json::from_value(report).ok())
}

/// This worker's own plugin ended: its report goes with it.
pub fn forget() {
    REPORT.forget();
}

/// The coordinator no longer runs the Claude proxy for this worker.
pub fn forget_coordinator() {
    COORDINATOR.forget();
}

/// The coordinator's side now: `serving`, `unreachable` (joined, its link
/// down), `no_proxy` (it runs none), or `off` (not joined).
fn coordinator_state() -> CoordinatorProxy {
    if !vendetta_base::proxies::joined() {
        CoordinatorProxy::Off
    } else if vendetta_base::link::link().is_none_or(|link| link.closed()) {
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
    let mut targets = Vec::new();
    let listed = current_targets().unwrap_or_default();
    // Joined, this worker's own agents on their own login: no proxy, but a row.
    if coordinator_state != CoordinatorProxy::Off
        && !listed
            .iter()
            .any(|target| target.id == vendetta_base::proxies::HOST)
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
    {
        let report = match target.login {
            Login::Own => own.as_ref(),
            Login::Coordinator => coordinator.as_ref(),
        };
        let reported = report.and_then(|report| {
            report
                .targets
                .iter()
                .find(|row| row.id == target.id)
                .cloned()
        });
        let why = unserved(target.login, coordinator_state);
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
            detail: None,
        });
    }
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
        source: if own.is_some() {
            source(&own)
        } else {
            source(&coordinator)
        },
        sources: ClaudeSources {
            own: source(&own),
            coordinator: source(&coordinator),
        },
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

    #[test]
    fn a_worker_that_cannot_read_its_targets_keeps_its_last_answer_of_its_own() {
        let unread = || Err(anyhow::anyhow!("Read sharing.json"));
        assert!(any_own(unread(), Some(true)));
        assert!(!any_own(unread(), Some(false)));
        assert!(!any_own(unread(), None));
        assert!(!any_own(Ok(Vec::new()), Some(true)));
    }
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
    fn reports_are_kept_only_in_their_shape_and_never_carry_more() {
        let good = json!({"source": {"present": true, "expires_ms": 5, "refreshed_ms": null, "refresh": null},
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
