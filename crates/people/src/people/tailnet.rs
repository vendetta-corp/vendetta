//! The worker's half of the plugin that exposes (its manifest's `exposes`;
//! Vendetta ships `tailscale`): the addresses it serves (this worker's app
//! endpoint, each instance's, and this host's coordinator when its table
//! names one, by port), the status it reports, and each
//! address's switch to its own name once that name answers. The plugin alone
//! runs `tailscale` or its like; without it, nothing here acts.
//!
//! The app endpoint is whatever plugin serves the `endpoint` method; the
//! address in use is kept here, in the worker's state (`app-address.json`),
//! never written into anyone's config.
//!
//! A supervised plugin may ask for a public path (`expose_public`), held
//! while its connection lives; the plugin that exposes serves it on the
//! internet only when its table's `public` names that plugin.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;
use vendetta_protocol::rpc::ui;
use vendetta_protocol::services::{ENDPOINT, Endpoint};

/// Where an app endpoint's address went, in a worker's state directory: the
/// admin's worker writes its own and each person's.
const MOVED: &str = "app-address.json";
/// The last endpoint a plugin served, so its restart keeps the target.
const SERVED: &str = "app-endpoint.json";
/// How long the plugin has to say what endpoint it runs.
const ENDPOINT_DEADLINE: Duration = Duration::from_secs(2);

/// The internet port public paths are served on.
pub const PUBLIC_PORT: u16 = 8443;
/// The most public names one plugin holds.
const PUBLIC_MAX: usize = 2;
/// The longest public path, in bytes.
const PATH_MAX: usize = 128;

/// One app endpoint the plugin serves: on its port, and at its own name; or
/// a plugin's public path.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Target {
    /// `admin`, `instance:NAME`, `coordinator`, `coordinator-app`, `web`, or
    /// `public:PLUGIN:NAME`.
    pub(super) id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) instance: Option<String>,
    pub(super) port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) path: Option<String>,
    pub(super) public: bool,
}

/// A public path a plugin asked for, held while its connection lives.
#[derive(Clone, Debug, PartialEq)]
struct Public {
    connection: u64,
    plugin: String,
    name: String,
    port: u16,
    path: String,
}

vendetta_instance::instance_local! {
    static PUBLIC: Mutex<Vec<Public>> = Mutex::new(Vec::new());
}

fn public_id(plugin: &str, name: &str) -> String {
    format!("public:{plugin}:{name}")
}

/// A public name: a lowercase label of at most 32.
fn public_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// `/NAME`, or `/NAME/…` of plain segments.
fn public_path(name: &str, path: &str) -> bool {
    let Some(rest) = path
        .strip_prefix('/')
        .and_then(|rest| rest.strip_prefix(name))
    else {
        return false;
    };
    path.len() <= PATH_MAX
        && (rest.is_empty() || rest.starts_with('/'))
        && rest.split('/').skip(1).all(|segment| {
            !segment.is_empty()
                && !segment.starts_with('.')
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        })
}

/// `expose_public`: plugin `plugin`'s `name`, on `connection`, replacing its
/// own earlier one. Whether the targets changed.
pub fn expose_public(connection: u64, plugin: &str, asked: &ui::ExposePublic) -> Result<bool> {
    ensure!(
        public_name(&asked.name),
        "expose_public: name is a lowercase label of at most 32 characters"
    );
    ensure!(asked.port != 0, "expose_public: port is a loopback port");
    ensure!(
        public_path(&asked.name, &asked.path),
        "expose_public: path is /{} or under it, at most {PATH_MAX} bytes",
        asked.name
    );
    let wanted = Public {
        connection,
        plugin: plugin.to_owned(),
        name: asked.name.clone(),
        port: asked.port,
        path: asked.path.clone(),
    };
    let mut held = PUBLIC.lock().unwrap();
    ensure!(
        !held
            .iter()
            .any(|other| other.name == wanted.name && other.plugin != wanted.plugin),
        "expose_public: {} is another plugin's",
        wanted.name
    );
    if held.contains(&wanted) {
        return Ok(false);
    }
    held.retain(|other| !(other.plugin == wanted.plugin && other.name == wanted.name));
    ensure!(
        held.iter()
            .filter(|other| other.plugin == wanted.plugin)
            .count()
            < PUBLIC_MAX,
        "expose_public: at most {PUBLIC_MAX} names per plugin"
    );
    held.push(wanted);
    Ok(true)
}

/// A connection ended: its public paths go. Whether any did.
pub fn forget_public(connection: u64) -> bool {
    let mut held = PUBLIC.lock().unwrap();
    let before = held.len();
    held.retain(|public| public.connection != connection);
    held.len() != before
}

/// The plugins the exposing plugin serves publicly: its table's `public`.
fn public_allowed() -> Vec<String> {
    let Ok(config) = vendetta_base::config::load_current() else {
        return Vec::new();
    };
    vendetta_plugins::enabled_plugins(&config.plugins)
        .filter(|(name, plugin)| plugin.manifest(name).exposes)
        .filter_map(|(_, plugin)| plugin.settings::<toml::Table>().ok())
        .filter_map(|table| table.get("public")?.as_array().cloned())
        .flatten()
        .filter_map(|plugin| plugin.as_str().map(str::to_owned))
        .collect()
}

/// Every public path held by a plugin the exposing plugin allows.
fn public_targets() -> Vec<Target> {
    let held = PUBLIC.lock().unwrap().clone();
    if held.is_empty() {
        return Vec::new();
    }
    let allowed = public_allowed();
    held.into_iter()
        .filter(|public| allowed.contains(&public.plugin))
        .map(|public| Target {
            id: public_id(&public.plugin, &public.name),
            instance: None,
            port: public.port,
            path: Some(public.path),
            public: true,
        })
        .collect()
}

/// The public target of this host's coordinator's webhooks.
const COORDINATOR_HOOKS: &str = "public:coordinator-webhooks:hooks";
/// The path the coordinator's webhooks plugin serves its hooks under.
const HOOKS_PATH: &str = "/hooks";

/// The path of public target `id`, while it is held.
fn held_path(id: &str) -> Option<String> {
    if id == COORDINATOR_HOOKS {
        return Some(HOOKS_PATH.to_owned());
    }
    PUBLIC
        .lock()
        .unwrap()
        .iter()
        .find(|public| public_id(&public.plugin, &public.name) == id)
        .map(|public| public.path.clone())
}

/// `wss://NODE:8443/PATH` for a public target the plugin serves.
fn public_url(node: &Value, target: &Value, path: &str) -> Option<String> {
    let host = node["host"].as_str().filter(|host| !host.is_empty())?;
    (target["port_state"] == "served").then(|| format!("wss://{host}:{PUBLIC_PORT}{path}"))
}

/// `public_address`: where `plugin`'s public `name` is served, from the
/// latest report.
pub fn public_address(plugin: &str, name: &str) -> ui::PublicUrl {
    let id = public_id(plugin, name);
    let off = ui::PublicUrl {
        url: None,
        state: "off".into(),
    };
    let Some(path) = held_path(&id) else {
        return off;
    };
    let Some(report) = REPORT.get() else {
        return off;
    };
    let Some(target) = report["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|target| target["id"] == id.as_str())
    else {
        return off;
    };
    ui::PublicUrl {
        url: public_url(&report["node"], target, &path),
        state: target["state"].as_str().unwrap_or("off").to_owned(),
    }
}

/// An address moved from an endpoint's own `public_url`, kept while that
/// `public_url` stays what it was.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Moved {
    pub from: String,
    pub url: String,
}

/// The address in use for an endpoint whose own address is `public_url`.
pub fn in_use(moved: Option<&Moved>, public_url: &str) -> String {
    match moved {
        Some(moved) if moved.from == public_url => moved.url.clone(),
        _ => public_url.to_owned(),
    }
}

pub(crate) fn read_moved(state: &Path) -> Option<Moved> {
    serde_json::from_slice(&std::fs::read(state.join(MOVED)).ok()?).ok()
}

pub(crate) fn write_moved(state: &Path, moved: &Moved) -> Result<()> {
    ensure!(
        moved.url.starts_with("wss://") && !moved.url.contains(char::is_whitespace),
        "An app address is a wss:// URL"
    );
    vendetta_protocol_rt::private_state_directory(state)?;
    vendetta_base::files::write_replacing(&state.join(MOVED), &serde_json::to_string(moved)?, 0o600)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Served {
    plugin: String,
    endpoint: Endpoint,
}

/// This worker's app endpoint: as the plugin serving `endpoint` says, or,
/// while that plugin is down but still enabled, as it last said. Only in
/// the worker; elsewhere [`app_address`] through it.
pub(super) fn endpoint() -> Option<Endpoint> {
    let state = vendetta_protocol_rt::state_directory();
    let path = state.join(SERVED);
    let kept: Option<Served> = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let listed = vendetta_plugins::services::list();
    let serving = listed["services"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|service| {
            service["methods"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|method| method["name"] == ENDPOINT)
        });
    if let Some(service) = serving {
        let name = service["name"].as_str().unwrap_or_default();
        let plugin = service["plugin"].as_str().unwrap_or_default().to_owned();
        let answer = vendetta_plugins::services::call_as_worker(
            name,
            ENDPOINT,
            json!({}),
            None,
            Some(ENDPOINT_DEADLINE),
            &std::sync::atomic::AtomicBool::new(false),
        );
        match answer.map(serde_json::from_value::<Option<Endpoint>>) {
            Ok(Ok(endpoint)) => {
                let served = endpoint.clone().map(|endpoint| Served { plugin, endpoint });
                if served != kept {
                    let saved = match &served {
                        Some(served) => vendetta_protocol_rt::private_state_directory(&state)
                            .and_then(|()| {
                                vendetta_base::files::write_replacing(
                                    &path,
                                    &serde_json::to_string(served)?,
                                    0o600,
                                )
                            }),
                        None => std::fs::remove_file(&path)
                            .or_else(|error| match error.kind() {
                                std::io::ErrorKind::NotFound => Ok(()),
                                _ => Err(error),
                            })
                            .map_err(Into::into),
                    };
                    if let Err(error) = saved {
                        eprintln!("App endpoint: keep {}: {error:#}", path.display());
                    }
                }
                return endpoint;
            }
            Ok(Err(error)) => eprintln!("App endpoint: {name} answered {ENDPOINT} oddly: {error}"),
            Err(error) => eprintln!("App endpoint: {name}: {error:#}"),
        }
    }
    let kept = kept?;
    let config = vendetta_base::config::load_current().ok()?;
    vendetta_plugins::enabled_plugins(&config.plugins)
        .any(|(name, _)| *name == kept.plugin)
        .then_some(kept.endpoint)
}

/// `app_address`: this worker's app endpoint's address in use and its port,
/// each null without an endpoint.
pub fn app_address() -> ui::Address {
    let Some(endpoint) = endpoint() else {
        return ui::Address::default();
    };
    let moved = read_moved(&vendetta_protocol_rt::state_directory());
    ui::Address {
        url: Some(in_use(moved.as_ref(), &endpoint.public_url)),
        port: endpoint.port(),
        web_address: endpoint.web_address,
    }
}

/// The app endpoint's address in use and its port, asked of this user's
/// worker from any process; nulls without one.
pub fn ask_app_address() -> (Option<String>, Option<u16>) {
    let answer = vendetta_protocol_rt::socket_path()
        .and_then(|socket| vendetta_protocol_rt::Client::connect(&socket, "app-address"))
        .and_then(|client| client.call_timeout("app_address", json!({}), Duration::from_secs(5)));
    match answer {
        Ok(answer) => (
            answer["url"].as_str().map(str::to_owned),
            answer["port"]
                .as_u64()
                .and_then(|port| u16::try_from(port).ok()),
        ),
        Err(_) => (None, None),
    }
}

/// This worker's endpoint, then every instance not being removed.
pub(super) fn current_targets() -> Result<Vec<Target>> {
    let mut targets = Vec::new();
    if let Some(port) = endpoint().as_ref().and_then(Endpoint::port) {
        targets.push(Target {
            id: "admin".into(),
            instance: None,
            port,
            path: None,
            public: false,
        });
    }
    let state = vendetta_protocol_rt::state_directory();
    for instance in crate::people::members::registry::Store::peek(&state)?.instances {
        if instance.state == crate::people::members::registry::State::Removing {
            continue;
        }
        targets.push(Target {
            id: format!("instance:{}", instance.name),
            instance: Some(instance.name),
            port: instance.port,
            path: None,
            public: false,
        });
    }
    targets.extend(web_target());
    targets.extend(coordinator_targets());
    targets.extend(public_targets());
    Ok(targets)
}

/// Whether the plugin that exposes has a `key` (a Service name, which may be empty).
fn exposing_names(config: &vendetta_base::config::Config, key: &str) -> bool {
    vendetta_plugins::enabled_plugins(&config.plugins).any(|(name, plugin)| {
        plugin.manifest(name).exposes
            && plugin
                .settings::<toml::Table>()
                .is_ok_and(|table| table.contains_key(key))
    })
}

/// Where `vendetta-web` listens on this host (`crates/web`).
const WEB_PORT: u16 = 8742;

/// This host's `vendetta-web`, while the plugin that exposes has a `web` key.
fn web_target() -> Option<Target> {
    let config = vendetta_base::config::load_current().ok()?;
    exposing_names(&config, "web").then(|| Target {
        id: "web".into(),
        instance: None,
        port: WEB_PORT,
        path: None,
        public: false,
    })
}

/// This host's coordinator, at its `listen` port, and its app
/// (`coordinator-app`, at its `[plugins.app] listen`, default 8743) when it
/// runs one, while the plugin that exposes has a `coordinator` key (its
/// Service name) and `coordinator.toml` exists; and its webhooks' `/hooks`,
/// published with Funnel, when it runs them and that plugin's `public`
/// names `webhooks`.
fn coordinator_targets() -> Vec<Target> {
    let Ok(config) = vendetta_base::config::load_current() else {
        return Vec::new();
    };
    let named = exposing_names(&config, "coordinator");
    let path = vendetta_base::settings::coordinator_file::config_path();
    if !named || !path.exists() {
        return Vec::new();
    }
    let coordinator = match vendetta_base::settings::coordinator_file::Config::load(&path) {
        Ok(coordinator) => coordinator,
        Err(error) => {
            eprintln!("Tailnet: the coordinator is not served: {error:#}");
            return Vec::new();
        }
    };
    let mut targets = vec![Target {
        id: "coordinator".into(),
        instance: None,
        port: coordinator.coordinator.listen.port(),
        path: None,
        public: false,
    }];
    if let Some(port) = coordinator_app_port(&coordinator.plugins) {
        targets.push(Target {
            id: "coordinator-app".into(),
            instance: None,
            port,
            path: None,
            public: false,
        });
    }
    if let Some(port) = coordinator_hooks_port(&coordinator.plugins)
        && public_allowed().iter().any(|plugin| plugin == "webhooks")
    {
        targets.push(Target {
            id: COORDINATOR_HOOKS.into(),
            instance: None,
            port,
            path: Some(HOOKS_PATH.into()),
            public: true,
        });
    }
    targets
}

/// The port of the coordinator's webhooks: its enabled `[plugins.webhooks]`'s
/// `listen`, default 8787.
fn coordinator_hooks_port(plugins: &toml::Table) -> Option<u16> {
    let hooks = plugins.get("webhooks")?.as_table()?;
    if hooks.get("enabled").and_then(toml::Value::as_bool) == Some(false) {
        return None;
    }
    match hooks.get("listen").and_then(toml::Value::as_str) {
        Some(listen) => listen
            .parse::<std::net::SocketAddr>()
            .ok()
            .map(|at| at.port()),
        None => Some(8787),
    }
}

/// The port of the coordinator's app: its enabled `[plugins.app]`'s `listen`.
fn coordinator_app_port(plugins: &toml::Table) -> Option<u16> {
    let app = plugins.get("app")?.as_table()?;
    if app.get("enabled").and_then(toml::Value::as_bool) == Some(false) {
        return None;
    }
    match app.get("listen").and_then(toml::Value::as_str) {
        Some(listen) => listen
            .parse::<std::net::SocketAddr>()
            .ok()
            .map(|at| at.port()),
        None => Some(8743),
    }
}

pub fn targets_value() -> Result<ui::ExposeTargetList> {
    let targets = current_targets()?
        .into_iter()
        .map(|target| ui::ExposeTarget {
            id: target.id,
            instance: target.instance,
            port: target.port,
            path: target.path,
            public: target.public,
        })
        .collect();
    Ok(ui::ExposeTargetList { targets })
}

vendetta_instance::instance_local! {
    static REPORT: crate::proxies::Report = crate::proxies::Report::new();
}

const NODE_FIELDS: &[&str] = &["host", "tags", "ports", "error"];
const TARGET_FIELDS: &[&str] = &[
    "id",
    "port",
    "port_state",
    "port_error",
    "service",
    "host",
    "state",
    "error",
    "note",
    "fix_steps",
];
const STEP_FIELDS: &[&str] = &["label", "detail", "url", "copy"];
/// The longest `note`, in characters.
const NOTE_MAX: usize = 500;
/// The most `fix_steps`.
const STEPS_MAX: usize = 4;
const LABEL_MAX: usize = 80;
const DETAIL_MAX: usize = 300;
/// The longest step's `copy`, in bytes.
const COPY_MAX: usize = 8 * 1024;

/// A report's shape: the node, and the targets, with only the fields the
/// status shows.
fn valid(report: &Value) -> bool {
    crate::proxies::valid_report(
        report,
        "node",
        |node| crate::proxies::only(node, NODE_FIELDS),
        1024,
        TARGET_FIELDS,
    ) && report["targets"]
        .as_array()
        .is_some_and(|targets| targets.iter().all(|target| target["id"].is_string()))
}

/// Text of at most `max` characters, with no control characters but those
/// `allowed`.
fn text(value: &Value, max: usize, allowed: &[char]) -> bool {
    value.as_str().is_some_and(|text| {
        text.chars().count() <= max
            && text
                .chars()
                .all(|c| !c.is_control() || allowed.contains(&c))
    })
}

/// A target's `note` and `fix_steps`, the plugin's words for the owner.
fn wording(target: &Value) -> Result<()> {
    if let Some(note) = target.get("note") {
        ensure!(
            text(note, NOTE_MAX, &[]),
            "expose_report: a note is text of at most {NOTE_MAX} characters, without control characters"
        );
    }
    let Some(steps) = target.get("fix_steps") else {
        return Ok(());
    };
    let steps = steps
        .as_array()
        .filter(|steps| steps.len() <= STEPS_MAX)
        .ok_or_else(|| {
            anyhow::anyhow!("expose_report: fix_steps is a list of at most {STEPS_MAX}")
        })?;
    for step in steps {
        let fields = step.as_object().ok_or_else(|| {
            anyhow::anyhow!("expose_report: a fix step is {{label, detail?, url?, copy?}}")
        })?;
        ensure!(
            fields.keys().all(|key| STEP_FIELDS.contains(&key.as_str())),
            "expose_report: a fix step is {{label, detail?, url?, copy?}}"
        );
        ensure!(
            text(&step["label"], LABEL_MAX, &[]),
            "expose_report: a fix step's label is text of at most {LABEL_MAX} characters"
        );
        if let Some(detail) = step.get("detail") {
            ensure!(
                text(detail, DETAIL_MAX, &[]),
                "expose_report: a fix step's detail is text of at most {DETAIL_MAX} characters"
            );
        }
        if let Some(url) = step.get("url") {
            ensure!(
                url.as_str().is_some_and(|url| {
                    url.len() <= 2048
                        && url
                            .strip_prefix("https://")
                            .is_some_and(|rest| !rest.is_empty())
                        && !url.contains(|c: char| c.is_whitespace() || c.is_control())
                }),
                "expose_report: a fix step's url is an https:// URL"
            );
        }
        if let Some(copy) = step.get("copy") {
            ensure!(
                copy.as_str().is_some_and(|copy| copy.len() <= COPY_MAX)
                    && text(copy, COPY_MAX, &['\n', '\t']),
                "expose_report: a fix step's copy is text of at most {COPY_MAX} bytes"
            );
        }
    }
    Ok(())
}

/// The plugin's report, kept until the next.
pub fn report(report: &ui::ExposeReport) -> Result<()> {
    let report = serde_json::to_value(report)?;
    ensure!(valid(&report), "expose_report takes {{node, targets}}");
    for target in report["targets"].as_array().into_iter().flatten() {
        wording(target)?;
    }
    REPORT.keep(report.clone());
    vendetta_instance::Builder::new()
        .name("tailnet-follow".into())
        .spawn(move || {
            if let Err(error) = follow(&report) {
                eprintln!("Tailnet addresses: {error:#}");
            }
        })?;
    Ok(())
}

/// The plugin ended: its report goes with it.
pub fn forget() {
    REPORT.forget();
}

/// `tailnet`: the latest report, each target with its addresses and a
/// sentence for the owner, or that the plugin is not running.
pub fn status_answer() -> ui::TailnetStatus {
    let Some(report) = REPORT
        .get()
        .and_then(|report| serde_json::from_value::<ui::ExposeReport>(report).ok())
    else {
        return ui::TailnetStatus::default();
    };
    let node = serde_json::to_value(&report.node).unwrap_or_default();
    let targets = report
        .targets
        .into_iter()
        .map(|target| {
            let address = address(&node, &serde_json::to_value(&target).unwrap_or_default());
            ui::TailnetTarget {
                id: target.id,
                port: target.port,
                port_state: target.port_state,
                port_error: target.port_error,
                service: target.service,
                host: target.host,
                state: target.state,
                error: target.error,
                fix_steps: target.fix_steps,
                port_url: address.port_url,
                service_url: address.service_url,
                url: address.url,
                note: address.note,
            }
        })
        .collect();
    ui::TailnetStatus {
        node: Some(report.node),
        targets,
        plugin: ui::PluginState::Running,
    }
}

/// [`status_answer`] as JSON, for the worker's own readers.
pub fn status() -> Value {
    serde_json::to_value(status_answer()).unwrap_or_default()
}

/// The status as a client reads it: from this worker, or `None` without
/// one or without the plugin.
pub fn read() -> Option<Value> {
    let client = vendetta_protocol_rt::Client::connect(
        &vendetta_protocol_rt::socket_path().ok()?,
        "tailnet",
    )
    .ok()?;
    let status = client.call("tailnet", json!({})).ok()?;
    (status["plugin"] == "running").then_some(status)
}

/// One target's entry in a status from [`status`] or [`read`].
pub fn target<'a>(status: &'a Value, id: &str) -> Option<&'a Value> {
    status["targets"]
        .as_array()?
        .iter()
        .find(|target| target["id"] == id)
}

/// What a target's address is and what the owner should know.
#[derive(Debug, PartialEq)]
pub(super) struct Address {
    /// `wss://NODE:PORT/v1`.
    pub(super) port_url: Option<String>,
    /// `wss://NAME.TAILNET/v1`.
    pub(super) service_url: Option<String>,
    /// The one in use: the name once it answers, else the port.
    pub url: Option<String>,
    pub(super) note: String,
}

fn web(url: &str) -> String {
    vendetta_protocol::web_base(url).unwrap_or_else(|| url.to_owned())
}

pub(super) fn address(node: &Value, target: &Value) -> Address {
    if let Some(id) = target["id"].as_str().filter(|id| id.starts_with("public:")) {
        return public_status(node, target, held_path(id).as_deref());
    }
    let node_host = node["host"].as_str().filter(|host| !host.is_empty());
    let port = target["port"].as_u64();
    let port_served = target["port_state"] == "served";
    let port_url = match (node_host, port) {
        (Some(host), Some(port)) if port_served => Some(format!("wss://{host}:{port}/v1")),
        _ => None,
    };
    let host = target["host"].as_str().filter(|host| !host.is_empty());
    let service_url = host.map(|host| format!("wss://{host}/v1"));
    let answering = target["state"] == "answering";
    let url = if answering {
        service_url.clone()
    } else {
        port_url.clone()
    };
    let until = port_url
        .as_deref()
        .map(|url| format!(" Until then: {}", web(url)))
        .unwrap_or_default();
    let service = target["service"].as_str().unwrap_or_default();
    let name = host.unwrap_or(service);
    let until = match target["state"].as_str() {
        Some("waiting" | "unavailable") => until,
        _ => String::new(),
    };
    // The plugin's words, else the state's.
    let said = target["note"].as_str().map(str::to_owned);
    let note = said.unwrap_or_else(|| match target["state"].as_str() {
        Some("answering") => format!(
            "Served at {}{}",
            service_url.as_deref().map(web).unwrap_or_default(),
            port_url
                .as_deref()
                .map(|url| format!("; the port address {} keeps working.", web(url)))
                .unwrap_or_else(|| ".".into())
        ),
        Some("waiting") => format!(
            "{} is waiting for approval.",
            if name.is_empty() { "Its name" } else { name }
        ),
        Some("unavailable") => format!(
            "{} cannot be served: {}.",
            if name.is_empty() { "Its name" } else { name },
            target["error"].as_str().unwrap_or("unknown error")
        ),
        _ => match port_url.as_deref() {
            Some(url) => format!("Served at {} only.", web(url)),
            None => format!(
                "Not served on the tailnet{}.",
                target["port_error"]
                    .as_str()
                    .map(|error| format!(": {error}"))
                    .unwrap_or_default()
            ),
        },
    });
    let note = format!("{note}{until}");
    Address {
        port_url,
        service_url,
        url,
        note,
    }
}

/// A public target's address and sentence: served on the internet at its
/// path, or why not.
fn public_status(node: &Value, target: &Value, path: Option<&str>) -> Address {
    let url = path.and_then(|path| public_url(node, target, path));
    let at = url.as_deref().unwrap_or("its path");
    let said = target["note"].as_str().map(str::to_owned);
    let note = said.unwrap_or_else(|| match target["state"].as_str() {
        Some("answering") => format!("Served publicly at {at}."),
        Some("waiting") => format!("Served publicly at {at}; not answering yet."),
        Some("unavailable") => format!(
            "Cannot be served publicly: {}.",
            target["error"].as_str().unwrap_or("unknown error")
        ),
        _ => format!(
            "Not served publicly{}.",
            target["port_error"]
                .as_str()
                .map(|error| format!(": {error}"))
                .unwrap_or_default()
        ),
    });
    Address {
        port_url: None,
        service_url: None,
        url,
        note,
    }
}

/// The address a `current` public_url should become, if any: only between
/// this target's port and name addresses, so a `public_url` set by hand to
/// anything else stays.
pub(super) fn switch_to(current: &str, address: &Address) -> Option<String> {
    let wanted = address.url.as_deref()?;
    let ours = [address.port_url.as_deref(), address.service_url.as_deref()];
    (current != wanted && ours.contains(&Some(current))).then(|| wanted.to_owned())
}

/// Every target's address in use: this worker's and each instance's.
fn follow(report: &Value) -> Result<()> {
    vendetta_instance::instance_local! {
        static FOLLOWING: Mutex<()> = Mutex::new(());
    }
    let _one = FOLLOWING.lock().unwrap();
    let node = &report["node"];
    for target in report["targets"].as_array().into_iter().flatten() {
        let address = address(node, target);
        let id = target["id"].as_str().unwrap_or_default();
        let result = if id == "admin" {
            follow_admin(&address)
        } else if let Some(name) = id.strip_prefix("instance:") {
            crate::people::members::follow_address(name, |current| switch_to(current, &address))
        } else {
            Ok(())
        };
        if let Err(error) = result {
            eprintln!("Tailnet address of {id}: {error:#}");
        }
    }
    Ok(())
}

/// This worker's own address in use, which its endpoint's plugin reads
/// (`app_address`), kept in its state.
fn follow_admin(address: &Address) -> Result<()> {
    let Some(endpoint) = endpoint() else {
        return Ok(());
    };
    let state = vendetta_protocol_rt::state_directory();
    let current = in_use(read_moved(&state).as_ref(), &endpoint.public_url);
    let Some(url) = switch_to(&current, address) else {
        return Ok(());
    };
    write_moved(
        &state,
        &Moved {
            from: endpoint.public_url,
            url: url.clone(),
        },
    )?;
    eprintln!("Your app endpoint's address is now {url}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node() -> Value {
        json!({"host": "arch.t.ts.net", "tags": ["tag:server"], "ports": [443, 8744]})
    }

    fn target(state: &str) -> Value {
        json!({"id": "instance:ana", "port": 8744, "port_state": "served",
            "service": "svc:vendetta-ana", "host": "vendetta-ana.t.ts.net", "state": state})
    }

    fn asked(name: &str, port: u16, path: &str) -> ui::ExposePublic {
        ui::ExposePublic {
            name: name.into(),
            port,
            path: path.into(),
        }
    }

    #[test]
    fn public_paths_are_a_plugins_own_and_go_with_its_connection() {
        for (name, path) in [
            ("voice", "/voice"),
            ("voice", "/voice/v1"),
            ("a-1", "/a-1/x.y"),
        ] {
            assert!(public_name(name) && public_path(name, path), "{path}");
        }
        for (name, path) in [
            ("voice", "voice"),
            ("voice", "/voices"),
            ("voice", "/voice/"),
            ("voice", "/voice//x"),
            ("voice", "/voice/../x"),
            ("voice", "/voice/a?b"),
            ("voice", &format!("/voice/{}", "a".repeat(PATH_MAX))),
        ] {
            assert!(!public_path(name, path), "{path}");
        }
        for name in ["", "Voice", "1voice", "vo ice", &"a".repeat(33)] {
            assert!(!public_name(name), "{name}");
        }
        assert!(expose_public(1, "voice-elevenlabs", &asked("voice", 8749, "/voice")).unwrap());
        // The same again changes nothing; a new port replaces it.
        assert!(!expose_public(1, "voice-elevenlabs", &asked("voice", 8749, "/voice")).unwrap());
        assert!(expose_public(1, "voice-elevenlabs", &asked("voice", 8750, "/voice")).unwrap());
        let refused = |connection, plugin: &str, args| {
            format!(
                "{:#}",
                expose_public(connection, plugin, &args).unwrap_err()
            )
        };
        assert!(refused(2, "other", asked("voice", 9000, "/voice")).contains("another plugin's"));
        assert!(refused(1, "voice-elevenlabs", asked("v", 9000, "/voice")).contains("path"));
        assert!(refused(1, "voice-elevenlabs", asked("v", 0, "/v")).contains("port"));
        expose_public(1, "voice-elevenlabs", &asked("hooks", 8751, "/hooks")).unwrap();
        assert!(refused(1, "voice-elevenlabs", asked("third", 1, "/third")).contains("at most 2"));
        assert_eq!(
            held_path("public:voice-elevenlabs:voice").as_deref(),
            Some("/voice")
        );
        // Nothing reported yet: off.
        assert_eq!(
            public_address("voice-elevenlabs", "voice"),
            ui::PublicUrl {
                url: None,
                state: "off".into()
            }
        );
        assert!(!forget_public(2));
        assert!(forget_public(1));
        assert_eq!(held_path("public:voice-elevenlabs:voice"), None);
    }

    #[test]
    fn a_public_target_is_addressed_at_its_path_on_the_public_port() {
        let node = node();
        let served = json!({"id": "public:p:voice", "port": 8749, "port_state": "served",
            "state": "answering"});
        let address = public_status(&node, &served, Some("/voice"));
        assert_eq!(
            address.url.as_deref(),
            Some("wss://arch.t.ts.net:8443/voice")
        );
        assert_eq!(
            address.note,
            "Served publicly at wss://arch.t.ts.net:8443/voice."
        );
        assert_eq!((address.port_url, address.service_url), (None, None));
        let taken = json!({"id": "public:p:voice", "port": 8749, "port_state": "taken",
            "port_error": "port 8443 also serves /files", "state": "off"});
        let address = public_status(&node, &taken, Some("/voice"));
        assert_eq!(address.url, None);
        assert_eq!(
            address.note,
            "Not served publicly: port 8443 also serves /files."
        );
        let refused = json!({"id": "public:p:voice", "port_state": "failed",
            "state": "unavailable", "error": "no funnel"});
        assert_eq!(
            public_status(&node, &refused, Some("/voice")).note,
            "Cannot be served publicly: no funnel."
        );
    }

    #[test]
    fn the_coordinators_app_is_served_while_enabled() {
        let plugins = |raw: &str| -> toml::Table { toml::from_str(raw).unwrap() };
        assert_eq!(coordinator_app_port(&plugins("")), None);
        assert_eq!(coordinator_app_port(&plugins("[app]\n")), Some(8743));
        assert_eq!(
            coordinator_app_port(&plugins("[app]\nlisten = \"127.0.0.1:9100\"\n")),
            Some(9100)
        );
        assert_eq!(
            coordinator_app_port(&plugins("[app]\nenabled = false\n")),
            None
        );
    }

    #[test]
    fn the_coordinators_hooks_are_published_at_their_port_while_enabled() {
        let plugins = |raw: &str| -> toml::Table { toml::from_str(raw).unwrap() };
        assert_eq!(coordinator_hooks_port(&plugins("")), None);
        assert_eq!(coordinator_hooks_port(&plugins("[webhooks]\n")), Some(8787));
        assert_eq!(
            coordinator_hooks_port(&plugins("[webhooks]\nlisten = \"127.0.0.1:8788\"\n")),
            Some(8788)
        );
        assert_eq!(
            coordinator_hooks_port(&plugins("[webhooks]\nenabled = false\n")),
            None
        );
        assert_eq!(held_path(COORDINATOR_HOOKS).as_deref(), Some("/hooks"));
    }

    #[test]
    fn a_name_is_used_only_once_it_answers() {
        let waiting = address(&node(), &target("waiting"));
        assert_eq!(waiting.url.as_deref(), Some("wss://arch.t.ts.net:8744/v1"));
        assert_eq!(
            waiting.note,
            "vendetta-ana.t.ts.net is waiting for approval. Until then: https://arch.t.ts.net:8744/"
        );
        let answering = address(&node(), &target("answering"));
        assert_eq!(
            answering.url.as_deref(),
            Some("wss://vendetta-ana.t.ts.net/v1")
        );
        assert!(
            answering
                .note
                .starts_with("Served at https://vendetta-ana.t.ts.net/")
        );
        let off = address(&node(), &target("unavailable"));
        assert_eq!(off.url.as_deref(), Some("wss://arch.t.ts.net:8744/v1"));
    }

    #[test]
    fn the_plugins_note_replaces_the_states_sentence() {
        let mut said = target("waiting");
        said["note"] = json!("Define it first.");
        assert_eq!(
            address(&node(), &said).note,
            "Define it first. Until then: https://arch.t.ts.net:8744/"
        );
        let mut answering = target("answering");
        answering["note"] = json!("Live.");
        assert_eq!(address(&node(), &answering).note, "Live.");
    }

    #[test]
    fn the_admins_note_names_its_port_address() {
        let node = json!({"host": "arch.example.ts.net", "tags": ["tag:ssh"], "ports": [8743]});
        let admin = json!({"id": "admin", "port": 8743, "port_state": "served",
            "service": "svc:vendetta", "host": "vendetta.example.ts.net", "state": "waiting"});
        let address = address(&node, &admin);
        assert_eq!(
            address.port_url.as_deref(),
            Some("wss://arch.example.ts.net:8743/v1")
        );
        assert!(
            address
                .note
                .ends_with("Until then: https://arch.example.ts.net:8743/"),
            "{}",
            address.note
        );
        assert_eq!(
            switch_to("wss://arch.example.ts.net:8743/v1", &address),
            None
        );
    }

    #[test]
    fn switching_stays_between_the_targets_own_addresses() {
        let answering = address(&node(), &target("answering"));
        assert_eq!(
            switch_to("wss://arch.t.ts.net:8744/v1", &answering).as_deref(),
            Some("wss://vendetta-ana.t.ts.net/v1")
        );
        assert_eq!(
            switch_to("wss://vendetta-ana.t.ts.net/v1", &answering),
            None
        );
        assert_eq!(switch_to("wss://elsewhere.example/v1", &answering), None);
        let lost = address(&node(), &target("waiting"));
        assert_eq!(
            switch_to("wss://vendetta-ana.t.ts.net/v1", &lost).as_deref(),
            Some("wss://arch.t.ts.net:8744/v1")
        );
        let mut unserved = target("waiting");
        unserved["port_state"] = json!("taken");
        assert_eq!(
            switch_to(
                "wss://vendetta-ana.t.ts.net/v1",
                &address(&node(), &unserved)
            ),
            None
        );
    }

    #[test]
    fn reports_carry_only_known_fields() {
        assert!(valid(
            &json!({"node": node(), "targets": [target("waiting")]})
        ));
        let mut extra = target("waiting");
        extra["token"] = json!("x");
        assert!(!valid(&json!({"node": node(), "targets": [extra]})));
        assert!(!valid(&json!({"node": node()})));
    }

    #[test]
    fn notes_and_fix_steps_stay_within_their_limits() {
        let mut said = target("waiting");
        said["note"] = json!("Define it.");
        said["fix_steps"] = json!([
            {"label": "Define it", "detail": "Opens the console", "url": "https://example.com/new"},
            {"label": "Or every name at once", "copy": "{\n\t\"a\": 1\n}"}
        ]);
        assert!(valid(&json!({"node": node(), "targets": [said]})));
        assert!(wording(&said).is_ok());
        let refused = |change: &dyn Fn(&mut Value)| {
            let mut target = said.clone();
            change(&mut target);
            wording(&target).is_err()
        };
        assert!(refused(&|t| t["note"] = json!("x".repeat(NOTE_MAX + 1))));
        assert!(!refused(&|t| t["note"] = json!("é".repeat(NOTE_MAX))));
        assert!(refused(&|t| t["note"] = json!("two\nlines")));
        assert!(refused(&|t| t["note"] = json!(1)));
        assert!(refused(
            &|t| t["fix_steps"] = Value::Array(vec![json!({"label": "a"}); 5])
        ));
        assert!(refused(&|t| t["fix_steps"] = json!({"label": "a"})));
        assert!(refused(
            &|t| t["fix_steps"] = json!([{"detail": "no label"}])
        ));
        assert!(refused(
            &|t| t["fix_steps"][0]["label"] = json!("x".repeat(LABEL_MAX + 1))
        ));
        assert!(refused(
            &|t| t["fix_steps"][0]["detail"] = json!("x".repeat(DETAIL_MAX + 1))
        ));
        assert!(refused(
            &|t| t["fix_steps"][0]["url"] = json!("http://example.com/")
        ));
        assert!(refused(
            &|t| t["fix_steps"][0]["url"] = json!("javascript:alert(1)")
        ));
        assert!(refused(
            &|t| t["fix_steps"][0]["url"] = json!("https://a b/")
        ));
        assert!(refused(
            &|t| t["fix_steps"][1]["copy"] = json!("x".repeat(COPY_MAX + 1))
        ));
        assert!(refused(&|t| t["fix_steps"][1]["copy"] = json!("bell\u{7}")));
        assert!(refused(&|t| t["fix_steps"][0]["token"] = json!("x")));
    }

    #[test]
    fn a_moved_address_holds_while_the_endpoint_keeps_its_own() {
        let moved = Moved {
            from: "wss://arch.t.ts.net:8743/v1".into(),
            url: "wss://vendetta-arch.t.ts.net/v1".into(),
        };
        assert_eq!(
            in_use(Some(&moved), "wss://arch.t.ts.net:8743/v1"),
            "wss://vendetta-arch.t.ts.net/v1"
        );
        // The owner set another address: theirs is in use.
        assert_eq!(
            in_use(Some(&moved), "wss://elsewhere.example/v1"),
            "wss://elsewhere.example/v1"
        );
        assert_eq!(in_use(None, "wss://a/v1"), "wss://a/v1");
        let root = vendetta_layers_testing::tempdir().unwrap();
        let state = root.path().join("state");
        assert_eq!(read_moved(&state), None);
        write_moved(&state, &moved).unwrap();
        assert_eq!(read_moved(&state), Some(moved));
        let bad = Moved {
            from: String::new(),
            url: "https://x/".into(),
        };
        assert!(write_moved(&state, &bad).is_err());
    }
}
