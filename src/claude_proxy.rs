//! The worker's half of the Claude proxy: which targets it serves (each of
//! the admin's sandboxes, and each person's sandboxes once their link reports
//! them or asks), and the status the plugin reports, read by
//! `vendetta claude-proxy status`. Never a token: the plugin alone reads the
//! admin's login.
//!
//! The same targets, with what the admin shares besides the login, are the
//! tools plugin's (`crate::tools`).

pub(crate) use crate::people::sharing::Login;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use vendetta_protocol::rpc::ui::{
    ClaudeDefault, ClaudeSources, ClaudeStatus, ClaudeTargetLogin, ClaudeTargetState,
    CoordinatorProxy, LoginSetting, LoginSource, PluginState, ProxyReport, ProxyTargetList,
};

/// The admin's name as this person's directory has it; inside a sandbox, or
/// unknown, "the admin": what a shared server's bridge calls them.
pub(crate) fn admin_name() -> String {
    crate::people::peers::identity::directory(&vendetta_protocol::state_directory(), None)
        .ok()
        .and_then(|directory| {
            directory
                .people
                .into_iter()
                .find(|person| person.admin)
                .map(|person| person.display_name)
        })
        .unwrap_or_else(|| "the admin".into())
}

/// Where a sandbox sees its target's folder: what the admin shares.
pub const MOUNT: &str = "/run/vendetta-claude";
/// Where a sandbox reaches the folder's sockets, `claude.sock` and the
/// tools gateway's: its link serves them there (`people::sandboxes::sockets`).
pub const LINK: &str = "/run/vendetta-link/claude";
/// The `vendetta` a sandbox's processes run, which runs the MCP bridge there.
pub const SANDBOX_BRIDGE: &str = "/usr/local/bin/vendetta";
pub const SOCKET: &str = "claude.sock";
/// What Claude runs with in a target: its native socket mode.
pub const PLACEHOLDER: &str = "ssh-placeholder";
/// Token mode: the forwarder's loopback address inside a sandbox, and the
/// constant token Claude sends it (the socket names the target).
pub const FORWARD: &str = "127.0.0.1:47111";
pub const TOKEN_MODE_TOKEN: &str = "vendetta-proxy";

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
        std::thread::spawn(move || {
            let Ok(upstream) = std::os::unix::net::UnixStream::connect(&socket) else {
                return;
            };
            let (Ok(mut client_read), Ok(mut upstream_write)) =
                (client.try_clone(), upstream.try_clone())
            else {
                return;
            };
            let (mut client_write, mut upstream_read) = (client, upstream);
            let up = std::thread::spawn(move || {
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

/// `[claude]`: where this worker's targets' Claude login comes from when
/// their entry names no source.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub login: Default,
}

/// `[claude] login`.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Default {
    /// The coordinator's proxy while joined to one that runs it, else this worker's.
    #[default]
    Auto,
    Own,
    Coordinator,
}

static CONFIGURATION: crate::config::Live<Settings> = crate::config::Live::new();

/// Configure from the config the worker runs with, and again on each reload.
pub fn configure(settings: &Settings) {
    CONFIGURATION.set(settings.clone());
}

fn settings() -> Settings {
    match CONFIGURATION.get() {
        Some(settings) => settings.clone(),
        // A command outside the worker reads the config itself.
        None => crate::config::load_current()
            .map(|config| config.claude)
            .unwrap_or_default(),
    }
}

/// `[claude] login` as written.
pub fn default_setting() -> Default {
    settings().login
}

/// The source a target whose entry names none takes now.
pub fn default_login() -> Login {
    match default_setting() {
        Default::Auto if crate::worker::proxies::claude() => Login::Coordinator,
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
    /// Where its Claude login comes from: this worker's proxy, or the coordinator's.
    pub login: Login,
    /// The admin's skills, MCP servers, and tools it gets, as the resolver says.
    pub shared: crate::tools::shared::Set,
    /// The `vendetta` its processes run, for the MCP bridge; none for a
    /// target that takes no tools.
    pub bridge: Option<PathBuf>,
}

/// An admin sandbox's target folder: `<state>/sandboxes/NAME/claude`.
pub fn sandbox_dir(sandbox_directory: &Path) -> PathBuf {
    sandbox_directory.join("claude")
}

/// A person's sandbox's target folder, in the admin's state directory.
pub fn person_sandbox_dir(person: &str, sandbox: &str) -> PathBuf {
    crate::people::person::sandbox_target(
        &crate::people::person::root(&vendetta_protocol::state_directory(), person),
        sandbox,
    )
}

/// A sandbox's target folder on this side: the admin's under its sandbox
/// folder; a person's in their folder, always, served what the admin's
/// resolver gives it.
pub fn sandbox_target_dir(sandbox_directory: &Path, sandbox: &str) -> Option<PathBuf> {
    match crate::people::person::current() {
        Some(person) => Some(person.sandbox_target(sandbox)),
        None => Some(sandbox_dir(sandbox_directory)),
    }
}

/// Before a sandbox runs or starts: its target folder exists (Docker would
/// make a missing bind source as root): the admin makes their own; a
/// person's is the admin's proxy's to make.
pub fn prepare_sandbox(dir: &Path, admin: bool) -> Result<()> {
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
    Ok(())
}

/// What a target gets from the resolver: the admin's Claude login and its
/// source, and the skills and servers shared with it.
fn given(
    store: &crate::people::sharing::Store,
    target: &crate::people::sharing::To,
    default: Login,
) -> (bool, Login, crate::tools::shared::Set) {
    use crate::people::sharing::What;
    let mut shared = crate::tools::shared::Set::default();
    let (mut claude, mut login) = (false, default);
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
    (claude, login, crate::tools::shared::shareable_now(shared))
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
    use crate::people::sharing::To;
    let mut targets = Vec::new();
    for (name, directory) in sandboxes {
        let (_, login, shared) = given(
            store,
            &To::Project {
                owner: None,
                name: name.clone(),
            },
            default,
        );
        targets.push(Target {
            id: format!("sandbox:{name}"),
            kind: "sandbox",
            instance: None,
            sandbox: Some(name.clone()),
            dir: sandbox_dir(directory),
            inside: LINK.into(),
            claude: true,
            login,
            shared,
            bridge: Some(SANDBOX_BRIDGE.into()),
        });
    }
    for person in people {
        for sandbox in reported.get(person).into_iter().flatten() {
            let (claude, login, shared) = given(
                store,
                &To::Project {
                    owner: Some(person.clone()),
                    name: sandbox.clone(),
                },
                default,
            );
            targets.push(Target {
                id: format!("instance:{person}/sandbox:{sandbox}"),
                kind: "sandbox",
                instance: Some(person.clone()),
                sandbox: Some(sandbox.clone()),
                dir: person_sandbox_dir(person, sandbox),
                inside: LINK.into(),
                claude,
                login,
                shared,
                bridge: Some(SANDBOX_BRIDGE.into()),
            });
        }
    }
    targets
}

/// The worker's current targets: none on a person's.
pub fn current_targets() -> Result<Vec<Target>> {
    if crate::people::person::is_person() {
        return Ok(Vec::new());
    }
    let state = vendetta_protocol::state_directory();
    let settings = match crate::people::sandboxes::link::links() {
        Some(links) => links.settings()?,
        None => crate::people::sandboxes::settings(None)?,
    };
    let sandboxes = settings
        .projects
        .keys()
        .filter_map(|name| {
            crate::people::sandboxes::Sandbox::new(&settings, name, &state)
                .ok()
                // An attached sandbox gets its box's proxies.
                .filter(|sandbox| !sandbox.attached)
                .map(|sandbox| (name.clone(), sandbox.directory))
        })
        .collect::<Vec<_>>();
    let people = served_people(&state)?;
    let reported = crate::proxies::reported_sandboxes();
    let store = crate::people::sharing::store::read(&state)?;
    let default = default_login();
    let mut targets = targets(&sandboxes, &people, &reported, &store, default);
    let (_, host_login, host_shared) = given(&store, &crate::people::sharing::To::Host, default);
    // The agents this worker starts on its own host take the
    // coordinator's login through a socket of their own (`worker::proxies`);
    // with this worker's, their own Claude's login as it is.
    if host_login == Login::Coordinator {
        let dir = crate::worker::proxies::dir();
        targets.push(Target {
            id: crate::coordinator::proxies::HOST.into(),
            kind: "worker",
            instance: None,
            sandbox: None,
            inside: dir.clone(),
            dir,
            claude: true,
            login: Login::Coordinator,
            shared: std::default::Default::default(),
            bridge: None,
        });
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
            login: host_login,
            shared,
            bridge: std::env::current_exe().ok(),
        });
    }
    // A sandbox's own skill or server of a name wins: a person has their own only there.
    for target in &mut targets {
        if let Some(sandbox) = &target.sandbox {
            let person = target
                .instance
                .as_deref()
                .unwrap_or(crate::tools::shared::SANDBOXES);
            target.shared =
                crate::tools::shared::without_sandbox_clashes(&target.shared, person, sandbox);
        }
    }
    Ok(targets)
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
pub fn targets_value(login: Login) -> Result<ProxyTargetList> {
    let targets = current_targets()?
        .iter()
        .filter(|target| target.kind != "host" && target.login == login)
        .map(Target::wire)
        .collect();
    Ok(ProxyTargetList { targets })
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
            login: self.login.into(),
            shared: (&self.shared).into(),
            bridge: self.bridge.clone(),
        }
    }
}

impl From<Login> for LoginSource {
    fn from(login: Login) -> Self {
        match login {
            Login::Own => Self::Own,
            Login::Coordinator => Self::Coordinator,
        }
    }
}

/// Whether any target takes this worker's own proxy: else, joined, its
/// plugin waits while the coordinator's serves them all. Read at most every
/// couple of seconds, as the supervisor asks often.
pub fn own_targets() -> bool {
    static LAST: std::sync::Mutex<Option<(std::time::Instant, bool)>> = std::sync::Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if let Some((at, own)) = *last
        && at.elapsed() < std::time::Duration::from_secs(2)
    {
        return own;
    }
    let own = current_targets().is_ok_and(|targets| {
        targets
            .iter()
            .any(|target| target.kind != "host" && target.login == Login::Own)
    });
    *last = Some((std::time::Instant::now(), own));
    own
}

/// The tools target of the agents this worker starts on its own host.
pub const HOST_TOOLS: &str = "agents";

/// Its folder: `<state>/tools/host`, whose `shared/plugin` their Claude loads.
pub fn host_tools_dir() -> PathBuf {
    vendetta_protocol::state_directory().join("tools/host")
}

/// This worker's own proxy's report, and the coordinator's for the targets it serves.
static REPORT: crate::proxies::Report = crate::proxies::Report::new();
static COORDINATOR: crate::proxies::Report = crate::proxies::Report::new();

/// A report's shape, checked before it is kept: the source and the targets,
/// with nothing beside the fields the status shows.
fn valid(report: &Value) -> bool {
    let Some(object) = report.as_object() else {
        return false;
    };
    let source_ok = report["source"].as_object().is_some_and(|source| {
        source.keys().all(|key| {
            matches!(
                key.as_str(),
                "present" | "expires_ms" | "refreshed_ms" | "refresh" | "synced"
            )
        })
    });
    let targets_ok = report["targets"].as_array().is_some_and(|targets| {
        targets.len() <= 4096
            && targets.iter().all(|target| {
                target.as_object().is_some_and(|fields| {
                    fields.keys().all(|key| {
                        matches!(
                            key.as_str(),
                            "id" | "kind"
                                | "instance"
                                | "sandbox"
                                | "state"
                                | "last_used_ms"
                                | "requests"
                                | "input_tokens"
                                | "output_tokens"
                                | "error"
                        )
                    })
                })
            })
    });
    object.len() == 2 && source_ok && targets_ok
}

/// A proxy's report, this worker's own or the coordinator's, kept until
/// the next. Returns whether it changed.
pub fn report(report: &ProxyReport, coordinator: bool) -> Result<bool> {
    let report = serde_json::to_value(report)?;
    anyhow::ensure!(valid(&report), "proxy_report takes {{source, targets}}");
    Ok(if coordinator { &COORDINATOR } else { &REPORT }.keep(report))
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
    if !crate::worker::proxies::joined() {
        CoordinatorProxy::Off
    } else if crate::worker::fleet::link().is_none_or(|link| link.closed()) {
        CoordinatorProxy::Unreachable
    } else if !crate::worker::proxies::claude() {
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
    let coordinator = kept(&COORDINATOR).filter(|_| crate::worker::proxies::claude());
    let mut targets = Vec::new();
    let listed = current_targets().unwrap_or_default();
    // Joined, this worker's own agents on their own login: no proxy, but a row.
    if coordinator_state != CoordinatorProxy::Off
        && !listed
            .iter()
            .any(|target| target.id == crate::coordinator::proxies::HOST)
        && !crate::people::person::is_person()
    {
        targets.push(ClaudeTargetLogin {
            state: ClaudeTargetState {
                id: crate::coordinator::proxies::HOST.into(),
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
