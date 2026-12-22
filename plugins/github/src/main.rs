//! Each person's own GitHub, as a provider (docs/protocol.md, "Providers"):
//! its Connections page and New project source are plugin UI
//! (docs/dev/plugin-ui.md). It connects with GitHub's device flow, keeps the token in this person's
//! state folder (`github/account.json`, 0600) and memory alone, lists their
//! repositories for New project, and serves the host's git from that token on
//! a socket in each of the person's folders the worker names, as the admin's
//! git proxy does: never inside a container, never to anyone else.
mod api;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_git_proxy::git::{self, Credential, Host};
use vendetta_plugin_rt::plugin_table;
use vendetta_protocol::{Event, Topic};
use vendetta_protocol_rt::{Client, Heartbeat};
use vendetta_socket_proxy::{
    http::Upstream,
    listen::{Handler, Limits, Listener, Slots, Spot, quiet_error, serve_again, stop_listener},
};

const ID: &str = "github";
/// The service the forges plugin takes the token from.
const SERVICE: &str = "github";
const HOST: &str = "github.com";
const STORE: &str = "github/account.json";
const RESYNC: Duration = Duration::from_secs(10);
/// A token this close to its expiry is refreshed first.
const REFRESH_AHEAD_MS: u64 = 5 * 60 * 1000;
const GIT_LIMITS: Limits = Limits {
    per_target: 8,
    per_person: 24,
    in_all: 64,
};

/// Your own GitHub account: your repositories for new projects, and GitHub git for you and your sandboxes from your token.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[schemars(extend("required" = ["client_id"]))]
#[serde(default, deny_unknown_fields)]
struct Settings {
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    /// The client ID of the GitHub OAuth App you sign in through; it is public, as
    /// device sign-in needs no secret. GitHub cannot be connected while it is unset.
    client_id: Option<String>,
    /// The GitHub to connect: `github.com`, or a GitHub Enterprise Server's host name.
    #[schemars(extend("default" = "github.com"))]
    host: Option<String>,
    /// For tests only: a stand-in for the GitHub website, on loopback.
    web: Option<String>,
    /// For tests only: a stand-in for the GitHub API, on loopback.
    api: Option<String>,
    /// For tests only: a stand-in for GitHub's git server, on loopback.
    git: Option<String>,
}

/// The connected account, as kept in `github.json`.
#[derive(Clone, Serialize, Deserialize)]
struct Stored {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_ms: Option<u64>,
    login: String,
    #[serde(default)]
    scopes: String,
    connected_ms: u64,
}

use vendetta_protocol::now_ms;

fn store_path() -> PathBuf {
    vendetta_protocol_rt::state_directory().join(STORE)
}

/// The GitHub this plugin serves: its host, web, API, and git addresses.
/// GitHub Enterprise Server answers its API under `/api/v3`.
struct Site {
    host: String,
    web: String,
    api: String,
    git: String,
}

impl Site {
    fn new(settings: &Settings) -> Result<Self> {
        let host = settings.host.as_deref().unwrap_or(HOST);
        anyhow::ensure!(
            git::valid_host(host),
            "plugins.github.host is a host name, such as github.com"
        );
        let web = format!("https://{host}");
        let api = if host == HOST {
            "https://api.github.com".to_owned()
        } else {
            format!("{web}/api/v3")
        };
        Ok(Self {
            host: host.to_owned(),
            web: api::checked_base(settings.web.as_deref().unwrap_or(&web), "web")?,
            api: api::checked_base(settings.api.as_deref().unwrap_or(&api), "api")?,
            git: api::checked_base(settings.git.as_deref().unwrap_or(&web), "git")?,
        })
    }
}

fn read_store() -> Option<Stored> {
    serde_json::from_slice(&std::fs::read(store_path()).ok()?).ok()
}

fn write_store(stored: &Stored) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    let path = store_path();
    if let Some(folder) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
    }
    let temporary = path.with_extension("json.tmp");
    let _ = std::fs::remove_file(&temporary);
    vendetta_protocol_rt::write_atomic(
        &temporary,
        &path,
        &serde_json::to_vec(stored)?,
        vendetta_protocol_rt::Atomic::UNSYNCED,
    )
}

/// What the provider shows: its status, and a code while connecting.
#[derive(Clone, Default)]
enum Status {
    #[default]
    NotConnected,
    Connecting {
        code: String,
        url: String,
        expires_ms: u64,
    },
    Connected,
    Error(String),
}

struct Shared {
    /// The host its git is served for, and its web address.
    host: String,
    web: String,
    api: Option<api::Api>,
    status: Mutex<(Status, Option<String>)>,
    stored: Mutex<Option<Stored>>,
    /// The connect under way, ended by a new connect, cancel, or disconnect.
    flow: Mutex<Option<Arc<AtomicBool>>>,
    changed: AtomicBool,
}

impl Shared {
    fn set(&self, status: Status, detail: Option<String>) {
        *self.status.lock().unwrap() = (status, detail);
        self.changed.store(true, Ordering::Release);
    }

    /// What the worker keeps: the git host served, and the settings each
    /// person's copy of this plugin takes.
    fn declaration(&self) -> Value {
        let mut provider = json!({
            "id": ID,
            "offers": [{"kind": "git_host", "hosts": [self.host]}],
        });
        if let Some(api) = &self.api {
            // A person's GitHub signs in through the admin's OAuth App.
            provider["inherit"] = json!({"client_id": api.client_id()});
        }
        provider
    }

    /// The Connections page's `provider` node: status, and a code while
    /// connecting.
    fn node(&self) -> Value {
        let mut node = json!({
            "kind": "provider", "name": "GitHub",
            "description": "Your GitHub account, for your projects",
            "icon": {"symbol": "code"}, "origin": "own",
        });
        if self.api.is_none() {
            node["state"] =
                json!({"status": "unavailable", "detail": "Set [plugins.github] client_id"});
            node["actions"] = json!([]);
            return node;
        }
        let (status, detail) = self.status.lock().unwrap().clone();
        let login = self
            .stored
            .lock()
            .unwrap()
            .as_ref()
            .map(|stored| stored.login.clone());
        let (state, actions) = match status {
            Status::NotConnected => (json!({"status": "not_connected"}), vec!["connect"]),
            Status::Connecting {
                code,
                url,
                expires_ms,
            } => (
                json!({"status": "connecting", "flow": {"kind": "device_code", "code": code, "url": url, "expires_ms": expires_ms}}),
                vec!["cancel"],
            ),
            Status::Connected => (
                json!({"status": "connected", "account": login}),
                vec!["disconnect"],
            ),
            Status::Error(text) if login.is_some() => (
                json!({"status": "error", "detail": text}),
                vec!["connect", "disconnect"],
            ),
            Status::Error(text) => (json!({"status": "error", "detail": text}), vec!["connect"]),
        };
        node["state"] = state;
        if let Some(detail) = detail
            && node["state"].get("detail").is_none()
        {
            node["state"]["detail"] = json!(detail);
        }
        node["actions"] = actions
            .into_iter()
            .map(|action| json!({"id": action, "on": {"action": action}}))
            .collect();
        node
    }

    /// The contributions: the Connections entry, and while connected the
    /// New project source.
    fn contributions(&self) -> Value {
        let mut contributions = vec![json!({
            "id": ID, "slot": "connections", "label": "GitHub",
            "icon": {"symbol": "code"}, "on": {"page": ID},
        })];
        if matches!(self.status.lock().unwrap().0, Status::Connected) {
            contributions.push(json!({
                "id": "github-source", "slot": "new_project", "label": "Copy from GitHub",
                "icon": {"symbol": "code"}, "on": {"action": "list"},
            }));
        }
        Value::Array(contributions)
    }

    /// The Connections page.
    fn page(&self) -> Value {
        json!({"page": ID, "title": "GitHub", "root": "provider",
            "nodes": {"provider": self.node()}})
    }

    /// The token, refreshed first when it is about to expire.
    fn token(&self) -> Option<Arc<String>> {
        let mut stored = self.stored.lock().unwrap();
        let current = stored.as_ref()?;
        if let (Some(expires), Some(refresh), Some(api)) =
            (current.expires_ms, current.refresh_token.clone(), &self.api)
            && expires <= now_ms() + REFRESH_AHEAD_MS
        {
            match api.refresh(&refresh) {
                Ok(token) => {
                    let mut next = current.clone();
                    next.access_token = token.access_token;
                    next.refresh_token = token.refresh_token.or(Some(refresh));
                    next.expires_ms = token.expires_in.map(|seconds| now_ms() + seconds * 1000);
                    if let Err(error) = write_store(&next) {
                        eprintln!("vendetta-github: keep the refreshed token: {error:#}");
                    }
                    *stored = Some(next);
                }
                Err(_) => {
                    drop(stored);
                    self.set(
                        Status::Error("GitHub did not renew the login: connect again".into()),
                        None,
                    );
                    return None;
                }
            }
        }
        stored
            .as_ref()
            .map(|stored| Arc::new(stored.access_token.clone()))
    }
}

/// The person's own token, for their git.
struct OwnLogin(Arc<Shared>);

impl Credential for OwnLogin {
    fn username(&self) -> String {
        self.0
            .stored
            .lock()
            .unwrap()
            .as_ref()
            .map_or_else(|| "x-access-token".into(), |stored| stored.login.clone())
    }

    fn token(&self) -> Option<Arc<String>> {
        self.0.token()
    }

    fn refused(&self) {
        self.0.set(
            Status::Error("GitHub refused the login: connect again".into()),
            None,
        );
    }

    fn unavailable(&self, _host: &str) -> String {
        "Vendetta: GitHub is not connected; connect it in Settings → Connections, or run vendetta providers connect github".into()
    }
}

/// The device flow, polled at GitHub's interval until it ends.
fn connect(shared: &Arc<Shared>) -> Result<Value> {
    let api = shared
        .api
        .as_ref()
        .context("Set [plugins.github] client_id")?;
    if let Some(previous) = shared.flow.lock().unwrap().take() {
        previous.store(true, Ordering::Release);
    }
    let code = api.device_code()?;
    let stop = Arc::new(AtomicBool::new(false));
    *shared.flow.lock().unwrap() = Some(stop.clone());
    let expires = Instant::now() + Duration::from_secs(code.expires_in);
    shared.set(
        Status::Connecting {
            code: code.user_code.clone(),
            url: code.verification_uri.clone(),
            expires_ms: now_ms() + code.expires_in * 1000,
        },
        None,
    );
    let shared = shared.clone();
    thread::Builder::new()
        .name("github-device-flow".into())
        .spawn(move || {
            let api = shared.api.as_ref().expect("checked");
            let mut interval = Duration::from_secs(code.interval);
            let outcome = loop {
                let deadline = Instant::now() + interval;
                while Instant::now() < deadline {
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(200));
                }
                if Instant::now() >= expires {
                    break Err("The code expired: connect again".to_owned());
                }
                match api.poll(&code.device_code) {
                    Ok(api::Poll::Pending) => {}
                    Ok(api::Poll::SlowDown) => interval += Duration::from_secs(5),
                    Ok(api::Poll::Expired) => break Err("The code expired: connect again".into()),
                    Ok(api::Poll::Denied) => {
                        break Err("GitHub said no: connect again to retry".into());
                    }
                    Ok(api::Poll::Token(token)) => {
                        break api
                            .user(&token.access_token)
                            .map(|login| (token, login))
                            .map_err(|error| format!("{error:#}"));
                    }
                    Err(error) => break Err(format!("{error:#}")),
                }
            };
            if stop.load(Ordering::Acquire) {
                return;
            }
            match outcome {
                Ok((token, login)) => {
                    let stored = Stored {
                        access_token: token.access_token,
                        refresh_token: token.refresh_token,
                        expires_ms: token.expires_in.map(|seconds| now_ms() + seconds * 1000),
                        login,
                        scopes: token.scope,
                        connected_ms: now_ms(),
                    };
                    if let Err(error) = write_store(&stored) {
                        shared.set(
                            Status::Error(format!("Could not keep the login: {error:#}")),
                            None,
                        );
                        return;
                    }
                    *shared.stored.lock().unwrap() = Some(stored);
                    shared.set(Status::Connected, None);
                }
                Err(detail) => shared.set(Status::NotConnected, Some(detail)),
            }
        })?;
    Ok(json!({}))
}

fn end_flow(shared: &Shared) {
    if let Some(flow) = shared.flow.lock().unwrap().take() {
        flow.store(true, Ordering::Release);
    }
}

/// The `github` service: the token for the forges plugin alone, which
/// lists the person's issues and pull requests with it and keeps it in
/// memory (docs/dev/forges.md).
fn serve_token(shared: &Shared, method: &str, caller: &Value) -> Result<Value> {
    anyhow::ensure!(method == "token", "GitHub serves no {method}");
    anyhow::ensure!(
        caller["kind"] == "plugin" && caller["plugin"] == "forges",
        "Only the forges plugin may take the GitHub token"
    );
    let token = shared.token().context("GitHub is not connected")?;
    let account = shared
        .stored
        .lock()
        .unwrap()
        .as_ref()
        .map(|stored| stored.login.clone());
    Ok(json!({"token": token.as_str(), "host": shared.host, "account": account}))
}

/// One call from a device or the CLI.
fn handle(shared: &Arc<Shared>, action: &str, args: &Value) -> Result<Value> {
    match action {
        "connect" => connect(shared),
        "cancel" => {
            end_flow(shared);
            let connected = shared.stored.lock().unwrap().is_some();
            shared.set(
                if connected {
                    Status::Connected
                } else {
                    Status::NotConnected
                },
                None,
            );
            Ok(json!({}))
        }
        "disconnect" => {
            end_flow(shared);
            *shared.stored.lock().unwrap() = None;
            match std::fs::remove_file(store_path()) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            shared.set(
                Status::NotConnected,
                Some(format!(
                    "GitHub keeps the grant until you revoke it at {}/settings/applications",
                    shared.web
                )),
            );
            Ok(json!({}))
        }
        "list" => {
            anyhow::ensure!(
                args["offer"]
                    .as_str()
                    .is_none_or(|offer| offer == "project_source"),
                "GitHub lists repositories only"
            );
            let api = shared
                .api
                .as_ref()
                .context("Set [plugins.github] client_id")?;
            let token = shared.token().context("GitHub is not connected")?;
            let repos = match api.repos(&token) {
                Ok(repos) => repos,
                Err(error) if error.is::<api::Unauthorized>() => {
                    OwnLogin(shared.clone()).refused();
                    bail!("GitHub refused the login: connect again");
                }
                Err(error) => return Err(error),
            };
            let query = args["query"].as_str().unwrap_or_default().to_lowercase();
            let items: Vec<Value> = repos
                .into_iter()
                .filter(|repo| {
                    query.is_empty()
                        || repo.full_name.to_lowercase().contains(&query)
                        || repo.description.as_deref().is_some_and(|text| text.to_lowercase().contains(&query))
                })
                .take(300)
                .map(|repo| {
                    json!({"id": repo.full_name, "title": repo.full_name, "subtitle": repo.description,
                        "private": repo.private, "updated_ms": repo.pushed_ms, "clone_url": repo.clone_url})
                })
                .collect();
            Ok(json!({"items": items}))
        }
        // The diff plugin's links: a branch's pull requests.
        "pulls" => {
            let api = shared
                .api
                .as_ref()
                .context("Set [plugins.github] client_id")?;
            let token = shared.token().context("GitHub is not connected")?;
            let repo = args["repo"].as_str().context("Name the repo")?;
            let branch = args["branch"].as_str().context("Name the branch")?;
            let pulls = api.pulls(&token, repo, branch)?;
            Ok(json!({"pulls": pulls.iter().map(|pull| json!({
                "number": pull.number, "url": pull.url, "state": pull.state})).collect::<Vec<_>>()}))
        }
        other => bail!("provider_unsupported: GitHub has no {other}"),
    }
}

/// Serves github.com git from the person's token in each of their folders
/// while connected, and removes the sockets and gitconfigs otherwise.
struct Git {
    hosts: Arc<Vec<Host>>,
    slots: Arc<Slots>,
    my_uid: u32,
    live: BTreeMap<String, (Spot, Listener)>,
    stats: Arc<git::Stats>,
}

impl Git {
    fn sync(&mut self, client: &Client, connected: bool) {
        let wanted: BTreeMap<String, Spot> = if connected {
            client
                .call("provider_targets", json!({"provider": ID}))
                .ok()
                .and_then(|value| value["targets"].as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|target| {
                    Some((
                        target["id"].as_str()?.to_owned(),
                        Spot {
                            id: target["id"].as_str()?.to_owned(),
                            dir: PathBuf::from(target["dir"].as_str()?),
                            inside: PathBuf::from(target["inside"].as_str()?),
                            uid: u32::try_from(target["uid"].as_u64()?).ok()?,
                            owner: String::new(),
                        },
                    ))
                })
                .filter(|(_, spot)| spot.uid == self.my_uid)
                .collect()
        } else {
            BTreeMap::new()
        };
        self.serve(wanted);
    }

    /// Serves exactly `wanted`, one whose folder was removed and made again too.
    fn serve(&mut self, wanted: BTreeMap<String, Spot>) {
        let gone: Vec<String> = self
            .live
            .iter()
            .filter(|(id, (spot, listener))| {
                wanted.get(*id) != Some(spot) || (!listener.present() && serve_again(&spot.dir))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            if let Some((spot, listener)) = self.live.remove(&id) {
                stop_listener(listener);
                git::remove_gitconfig(&spot.dir);
            }
        }
        for (id, spot) in wanted {
            if self.live.contains_key(&id) {
                continue;
            }
            let (hosts, stats, name) = (self.hosts.clone(), self.stats.clone(), id.clone());
            let handler: Handler = Arc::new(move |stream| {
                let context = git::Connection {
                    id: format!("github {name}"),
                    hosts: hosts.clone(),
                    stats: stats.clone(),
                };
                if let Err(error) = git::serve(stream, &context) {
                    quiet_error(&context.id, &error);
                }
            });
            match git::serve_target(&spot, &self.hosts, &self.slots, handler) {
                Ok(listener) => {
                    self.live.insert(id, (spot, listener));
                }
                Err(error) => eprintln!("vendetta-github: {id}: {error:#}"),
            }
        }
    }

    fn stop(&mut self) {
        for (_, (_, listener)) in std::mem::take(&mut self.live) {
            stop_listener(listener);
        }
    }
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-github", run);
}

fn run() -> Result<()> {
    let explicit = vendetta_plugin_rt::config_flag(
        "vendetta-github",
        env!("CARGO_PKG_VERSION"),
        "Your own GitHub as a provider; started by the notification worker",
    );
    vendetta_protocol_rt::supervise()?;
    let config = plugin_table::<Settings>(explicit.as_deref(), "github")?;
    let settings = config.settings.unwrap_or_default();
    let site = Site::new(&settings)?;
    let api = match &settings.client_id {
        Some(client_id) => Some(api::Api::new(&site.web, &site.api, client_id)?),
        None => None,
    };
    let upstream = Upstream::parse(&site.git)?;
    let stored = read_store();
    let connected = stored.is_some();
    let shared = Arc::new(Shared {
        host: site.host.clone(),
        web: site.web.clone(),
        api,
        status: Mutex::new((
            if connected {
                Status::Connected
            } else {
                Status::NotConnected
            },
            None,
        )),
        stored: Mutex::new(stored),
        flow: Mutex::new(None),
        changed: AtomicBool::new(true),
    });
    if let Ok(meta) = std::fs::metadata(store_path())
        && meta.permissions().mode() & 0o077 != 0
    {
        std::fs::set_permissions(store_path(), std::fs::Permissions::from_mode(0o600))?;
    }
    let client = Arc::new(Client::from_env("github")?);
    let heartbeat = Heartbeat::new("GitHub", Duration::from_secs(120));
    client.subscribe(&[Topic::UiCalls, Topic::Sandboxes, Topic::ServiceCalls])?;
    client.call(
        "set_services",
        json!({"services": [{"name": SERVICE, "methods": [{"name": "token",
            "callers": ["plugin"], "deadline_ms": 15_000, "max_calls": 2}]}]}),
    )?;
    client.call("report_health", json!({"state": "running"}))?;
    // SAFETY: getuid has no failure mode.
    let my_uid = unsafe { libc::getuid() };
    let mut git = Git {
        hosts: Arc::new(vec![Host::new(
            &site.host,
            true,
            upstream,
            Arc::new(OwnLogin(shared.clone())),
        )]),
        slots: Slots::new(GIT_LIMITS),
        my_uid,
        live: BTreeMap::new(),
        stats: Arc::default(),
    };
    let mut synced = Instant::now() - RESYNC;
    let mut declared = String::new();
    while heartbeat.running(&client)? {
        if shared.changed.swap(false, Ordering::AcqRel) {
            let provider = shared.declaration();
            let text = provider.to_string();
            if text != declared {
                client.call("set_providers", json!({"providers": [provider]}))?;
                declared = text;
            }
            // The page first: a contribution never names a page not there yet.
            client.call("ui_set_page", shared.page())?;
            client.call(
                "ui_set_contributions",
                json!({"contributions": shared.contributions()}),
            )?;
            synced = Instant::now() - RESYNC;
        }
        if synced.elapsed() >= RESYNC {
            synced = Instant::now();
            let connected = matches!(shared.status.lock().unwrap().0, Status::Connected);
            git.sync(&client, connected);
        }
        match client.next_event(Duration::from_millis(500))? {
            Some(Event::UiCall { call, plugin }) if plugin == ID => {
                let (shared, client) = (shared.clone(), client.clone());
                thread::Builder::new()
                    .name("github-call".into())
                    .spawn(move || {
                        let taken = client.call("ui_take", json!({"call": call}));
                        let Ok(taken) = taken else { return };
                        let action = taken["action"].as_str().unwrap_or_default();
                        // A search comes as the caller's context; the rest as published.
                        let mut args = taken["args"].clone();
                        for field in ["query", "cursor"] {
                            if let Some(value) = taken["context"][field].as_str() {
                                args[field] = json!(value);
                            }
                        }
                        let reply = match handle(&shared, action, &args) {
                            Ok(result) => json!({"call": call, "result": result}),
                            Err(error) => json!({"call": call, "error": format!("{error:#}")}),
                        };
                        if let Err(error) = client.call("ui_reply", reply) {
                            eprintln!("vendetta-github: answer a call: {error:#}");
                        }
                    })
                    .map_err(|error| anyhow!("Start a call: {error}"))?;
            }
            Some(Event::ServiceCall { call, service }) if service == SERVICE => {
                let (shared, client) = (shared.clone(), client.clone());
                thread::Builder::new()
                    .name("github-token".into())
                    .spawn(move || {
                        let Ok(taken) = client.call("service_take", json!({"call": call})) else {
                            return;
                        };
                        let method = taken["method"].as_str().unwrap_or_default();
                        let reply = match serve_token(&shared, method, &taken["caller"]) {
                            Ok(result) => json!({"call": call, "result": result}),
                            Err(error) => json!({"call": call, "error": format!("{error:#}")}),
                        };
                        // Never resent: a lost answer is the caller's to retry.
                        let _ = client.call("service_reply", reply);
                    })
                    .map_err(|error| anyhow!("Start a call: {error}"))?;
            }
            Some(Event::Sandboxes) => synced = Instant::now() - RESYNC,
            _ => {}
        }
    }
    end_flow(&shared);
    git.stop();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("github");
    }

    fn shared(api: bool) -> Shared {
        Shared {
            host: HOST.into(),
            web: "https://github.com".into(),
            api: api.then(|| {
                api::Api::new("http://127.0.0.1:1", "http://127.0.0.1:1", "Ov23liTest").unwrap()
            }),
            status: Mutex::default(),
            stored: Mutex::new(None),
            flow: Mutex::new(None),
            changed: AtomicBool::new(false),
        }
    }

    #[test]
    fn the_declaration_follows_the_state_and_never_carries_the_token() {
        let unconfigured = shared(false).node();
        assert_eq!(unconfigured["state"]["status"], "unavailable");
        let shared = shared(true);
        assert_eq!(
            shared.node()["actions"],
            json!([{"id": "connect", "on": {"action": "connect"}}])
        );
        assert_eq!(shared.contributions().as_array().unwrap().len(), 1);
        shared.set(
            Status::Connecting {
                code: "ABCD-1234".into(),
                url: "https://github.com/login/device".into(),
                expires_ms: 9,
            },
            None,
        );
        let connecting = shared.node();
        assert_eq!(connecting["state"]["flow"]["code"], "ABCD-1234");
        assert_eq!(connecting["actions"][0]["id"], "cancel");
        *shared.stored.lock().unwrap() = Some(Stored {
            access_token: "SECRET-TOKEN".into(),
            refresh_token: None,
            expires_ms: None,
            login: "octocat".into(),
            scopes: "repo".into(),
            connected_ms: 1,
        });
        shared.set(Status::Connected, None);
        let connected = shared.page();
        assert_eq!(
            connected["nodes"]["provider"]["state"]["account"],
            "octocat"
        );
        assert_eq!(shared.contributions()[1]["slot"], "new_project");
        let declared = shared.declaration();
        for shown in [&connected, &declared, &shared.contributions()] {
            assert!(!shown.to_string().contains("SECRET-TOKEN"));
        }
        assert_eq!(declared["offers"][0]["hosts"], json!(["github.com"]));
    }

    #[test]
    fn a_folder_made_again_is_served_again_and_a_target_gone_leaves_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let holder = directory.path().join("shop");
        let spot = Spot {
            id: "sandbox:shop".into(),
            dir: holder.join("github"),
            inside: "/run/vendetta-providers/github".into(),
            // SAFETY: getuid has no failure mode.
            uid: unsafe { libc::getuid() },
            owner: String::new(),
        };
        let mut git = Git {
            hosts: Arc::new(Vec::new()),
            slots: Slots::new(GIT_LIMITS),
            my_uid: spot.uid,
            live: BTreeMap::new(),
            stats: Arc::default(),
        };
        let wanted = BTreeMap::from([(spot.id.clone(), spot.clone())]);
        let (socket, config) = (spot.dir.join(git::SOCKET), spot.dir.join(git::CONFIG));
        git.serve(wanted.clone());
        assert!(socket.exists() && config.exists());
        // Its sandbox removed: nothing is made anew under the removal.
        std::fs::remove_dir_all(&holder).unwrap();
        git.serve(wanted.clone());
        assert!(!holder.exists());
        // Remade by its name.
        std::fs::create_dir(&holder).unwrap();
        git.serve(wanted);
        assert!(socket.exists() && config.exists());
        git.serve(BTreeMap::new());
        assert!(!socket.exists() && !config.exists());
    }

    #[test]
    fn the_token_goes_to_the_forges_plugin_alone() {
        let shared = shared(true);
        let forges = json!({"kind": "plugin", "plugin": "forges"});
        let error = serve_token(&shared, "token", &forges).unwrap_err();
        assert!(format!("{error:#}").contains("not connected"));
        *shared.stored.lock().unwrap() = Some(Stored {
            access_token: "gho_secret".into(),
            refresh_token: None,
            expires_ms: None,
            login: "octocat".into(),
            scopes: "repo".into(),
            connected_ms: 1,
        });
        let answer = serve_token(&shared, "token", &forges).unwrap();
        assert_eq!(answer["token"], "gho_secret");
        assert_eq!(
            (answer["host"].as_str(), answer["account"].as_str()),
            (Some(HOST), Some("octocat"))
        );
        for caller in [
            json!({"kind": "plugin", "plugin": "diff"}),
            json!({"kind": "owner"}),
            json!({"kind": "any", "plugin": "forges"}),
        ] {
            assert!(serve_token(&shared, "token", &caller).is_err(), "{caller}");
        }
        assert!(serve_token(&shared, "repos", &forges).is_err());
    }

    #[test]
    fn the_host_names_its_web_api_and_git() {
        let site = |text: &str| {
            let config = vendetta_plugin_rt::parse_plugin_table::<Settings>(text, "github")?;
            Site::new(&config.settings.unwrap_or_default())
        };
        let public = site("").unwrap();
        assert_eq!(
            (
                public.host.as_str(),
                public.web.as_str(),
                public.api.as_str(),
                public.git.as_str()
            ),
            (
                "github.com",
                "https://github.com",
                "https://api.github.com",
                "https://github.com"
            )
        );
        let enterprise = site("[plugins.github]\nhost = \"git.example.com\"\n").unwrap();
        assert_eq!(
            (
                enterprise.web.as_str(),
                enterprise.api.as_str(),
                enterprise.git.as_str()
            ),
            (
                "https://git.example.com",
                "https://git.example.com/api/v3",
                "https://git.example.com"
            )
        );
        assert!(site("[plugins.github]\nhost = \"https://github.com\"\n").is_err());
        assert!(site("[plugins.github]\nhost = \"GitHub.com\"\n").is_err());
    }
}
