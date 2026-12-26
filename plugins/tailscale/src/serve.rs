//! One pass: what tailscale serves now, each target's port and name served
//! (only where nothing else holds them), each name checked, and the entries
//! this plugin made for targets that are gone removed.

use crate::Settings;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// A command that does not end in this long is killed and fails.
const LIMIT: Duration = Duration::from_secs(20);
/// At most this much of a command's output is kept.
const OUTPUT: u64 = 16 * 1024 * 1024;
/// A name that answered reads as lost only after this many misses in a row.
const MISSES: u32 = 3;
/// Misses closer together than this count as one;
/// `VENDETTA_TEST_TAILSCALE_MISS_SPACING_MS` in a test.
const MISS_SPACING: Duration = Duration::from_secs(5);

/// The target of this computer's coordinator (`[plugins.tailscale] coordinator`).
const COORDINATOR: &str = "coordinator";
/// The coordinator's own app, at its Service name and `-app`.
const COORDINATOR_APP: &str = "coordinator-app";
/// `vendetta-web`, by its id.
const WEB: &str = "web";
/// The node port public paths are served on, with Funnel.
pub(crate) const PUBLIC_PORT: u16 = 8443;

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Target {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) instance: Option<String>,
    pub(crate) port: u16,
    /// A public target's path, served on [`PUBLIC_PORT`] with Funnel.
    #[serde(default)]
    pub(crate) path: Option<String>,
    #[serde(default)]
    pub(crate) public: bool,
}

impl Target {
    /// The target as the owner knows it.
    fn words(&self) -> String {
        match (&self.instance, self.id.as_str()) {
            (Some(name), _) => format!("{name}'s app"),
            (None, WEB) => "vendetta-web".into(),
            (None, COORDINATOR) => "the coordinator".into(),
            (None, COORDINATOR_APP) => "the coordinator's app".into(),
            _ => "your app".into(),
        }
    }

    /// The setting its Service name comes from.
    fn key(&self) -> &'static str {
        match (&self.instance, self.id.as_str()) {
            (Some(_), _) => "prefix",
            (None, WEB) => "web",
            (None, COORDINATOR | COORDINATOR_APP) => "coordinator",
            _ => "admin",
        }
    }
}

/// The entries this plugin made or took over for a target, so it removes
/// only its own.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct Owned {
    #[serde(default)]
    ports: BTreeSet<u16>,
    #[serde(default)]
    services: BTreeSet<String>,
    /// Paths on [`PUBLIC_PORT`].
    #[serde(default)]
    public: BTreeSet<String>,
}

/// What `tailscale serve status --json` shows.
#[derive(Debug, Default)]
pub(crate) struct Status {
    /// Every port it serves on the node, whatever to.
    pub(crate) ports: BTreeSet<u16>,
    /// The `/` proxy of each node HTTPS port.
    pub(crate) proxies: BTreeMap<u16, String>,
    /// Every path's proxy, or `""` for another handler, of each node HTTPS port.
    pub(crate) handlers: BTreeMap<u16, BTreeMap<String, String>>,
    /// The node ports Funnel publishes.
    pub(crate) funnel: BTreeSet<u16>,
    /// Each service's host name and its port 443 `/` proxy.
    pub(crate) services: BTreeMap<String, (Option<String>, Option<String>)>,
}

pub(crate) fn parse_status(json: &str) -> Result<Status> {
    let value: Value = if json.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(json).context("Parse tailscale serve status")?
    };
    let mut status = Status::default();
    let ports = |value: &Value| -> Vec<u16> {
        value
            .as_object()
            .map(|tcp| tcp.keys().filter_map(|port| port.parse().ok()).collect())
            .unwrap_or_default()
    };
    status.ports.extend(ports(&value["TCP"]));
    if let Some(web) = value["Web"].as_object() {
        for (host, site) in web {
            let Some(port) = host.rsplit(':').next().and_then(|p| p.parse().ok()) else {
                continue;
            };
            status.ports.insert(port);
            if let Some(proxy) = site["Handlers"]["/"]["Proxy"].as_str() {
                status.proxies.insert(port, proxy.to_owned());
            }
            let paths = status.handlers.entry(port).or_default();
            for (path, handler) in site["Handlers"].as_object().into_iter().flatten() {
                let proxy = handler["Proxy"].as_str().unwrap_or_default();
                paths.insert(path.clone(), proxy.to_owned());
            }
        }
    }
    for (host, on) in value["AllowFunnel"].as_object().into_iter().flatten() {
        if on == true
            && let Some(port) = host.rsplit(':').next().and_then(|p| p.parse().ok())
        {
            status.funnel.insert(port);
        }
    }
    if let Some(services) = value["Services"].as_object() {
        for (name, service) in services {
            let mut host = None;
            let mut proxy = None;
            for (key, site) in service["Web"].as_object().into_iter().flatten() {
                if let Some(name) = key.strip_suffix(":443") {
                    host = Some(name.to_owned());
                    proxy = site["Handlers"]["/"]["Proxy"].as_str().map(str::to_owned);
                }
            }
            status.services.insert(name.clone(), (host, proxy));
        }
    }
    Ok(status)
}

/// A service name: a DNS label, `_` read as `-`.
pub(crate) fn service_name(prefix: &str, name: &str) -> Option<String> {
    let label = format!("{prefix}{name}").replace('_', "-");
    let valid = !label.is_empty()
        && label.len() <= 63
        && label.starts_with(|c: char| c.is_ascii_lowercase())
        && !label.ends_with('-')
        && label
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    valid.then(|| format!("svc:{label}"))
}

/// A command's output, bounded in time; its first line of stderr on failure.
/// Both pipes are read while it runs, so output past a pipe's buffer never
/// blocks it.
fn output(argv: &[String]) -> Result<String> {
    let (program, args) = argv.split_first().context("No program")?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Run {program}"))?;
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.by_ref().take(OUTPUT).read_to_end(&mut bytes);
                let _ = std::io::copy(&mut pipe, &mut std::io::sink());
            }
            let _ = sender.send(String::from_utf8_lossy(&bytes).into_owned());
        });
        receiver
    };
    let stdout = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let stderr = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let deadline = Instant::now() + LIMIT;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("{program} did not finish in {} s", LIMIT.as_secs());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // The pipes close with the child, unless it left a process holding them.
    let rest = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_secs(1));
    let stdout = stdout.recv_timeout(rest).unwrap_or_default();
    let stderr = stderr
        .recv_timeout(Duration::from_secs(1))
        .unwrap_or_default();
    if !status.success() {
        let said = stderr
            .lines()
            .chain(stdout.lines())
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("no output");
        let said: String = said.chars().take(200).collect();
        anyhow::bail!("{said}");
    }
    Ok(stdout)
}

/// What one target reports, and how often its name missed since it answered.
#[derive(Default)]
struct Seen {
    answering: bool,
    misses: u32,
    /// When the last miss counted: passes on a burst of events count once.
    missed: Option<Instant>,
}

pub(crate) struct Server {
    admin: Option<String>,
    prefix: Option<String>,
    coordinator: Option<String>,
    web: Option<String>,
    tailscale: Vec<String>,
    curl: String,
    owned_path: PathBuf,
    owned: Owned,
    seen: BTreeMap<String, Seen>,
    /// The names refused on the last pass, each written to the log once.
    refused: BTreeSet<String>,
}

impl Server {
    pub(crate) fn new(settings: &Settings, owned_path: PathBuf) -> Server {
        let owned = std::fs::read(&owned_path)
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default();
        Server {
            admin: settings.admin.clone(),
            prefix: settings.prefix.clone(),
            coordinator: settings.coordinator.clone(),
            web: settings.web.clone(),
            tailscale: settings.tailscale.clone(),
            curl: settings.curl.clone(),
            owned_path,
            owned,
            seen: BTreeMap::new(),
            refused: BTreeSet::new(),
        }
    }

    fn tailscale(&self, args: &[&str]) -> Result<String> {
        let mut argv = self.tailscale.clone();
        argv.extend(args.iter().map(|arg| (*arg).to_owned()));
        output(&argv)
    }

    fn save(&self) {
        let write = || -> Result<()> {
            let directory = self.owned_path.parent().context("No parent")?;
            vendetta_protocol_rt::private_state_directory(directory)?;
            let temporary = self.owned_path.with_extension("json.tmp");
            std::fs::write(&temporary, serde_json::to_vec_pretty(&self.owned)?)?;
            std::fs::rename(&temporary, &self.owned_path)?;
            Ok(())
        };
        if let Err(error) = write() {
            eprintln!("vendetta-tailscale: keep owned entries: {error:#}");
        }
    }

    /// Whether `url` answers with any HTTP status from here.
    fn answers(&self, url: &str) -> bool {
        output(&[
            self.curl.clone(),
            "-sS".into(),
            "-o".into(),
            "/dev/null".into(),
            "-m".into(),
            "5".into(),
            "-w".into(),
            "%{http_code}".into(),
            url.to_owned(),
        ])
        .is_ok_and(|code| {
            let code = code.trim();
            code.len() == 3 && code != "000"
        })
    }

    /// A target's Service name on the node `host`: the configured names, or
    /// by default ones after the node, so two machines on a tailnet differ.
    fn service_for(&self, target: &Target, host: &str) -> Option<String> {
        if target.id == WEB {
            // Empty names none.
            return service_name("", self.web.as_deref()?);
        }
        let app = target.id == COORDINATOR_APP;
        if target.id == COORDINATOR || app {
            return match self.coordinator.as_deref() {
                Some("") => None,
                name => service_name(
                    "",
                    &format!(
                        "{}{}",
                        name.unwrap_or("vendetta-coordinator"),
                        if app { "-app" } else { "" }
                    ),
                ),
            };
        }
        let node = host
            .split('.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match &target.instance {
            None => match &self.admin {
                Some(admin) => service_name("", admin),
                None => service_name("vendetta-", &node),
            },
            Some(name) => match &self.prefix {
                Some(prefix) if prefix.is_empty() => None,
                Some(prefix) => service_name(prefix, name),
                None => service_name(&format!("vendetta-{node}-"), name),
            },
        }
    }

    /// Which target has each name on this machine: the first of those that ask for it, and
    /// `vendetta-web` only where no other does, so a name in use never moves to it.
    fn holders<'a>(&self, targets: &'a [Target], host: &str) -> BTreeMap<String, &'a Target> {
        let mut holders = BTreeMap::new();
        let (web, others): (Vec<_>, Vec<_>) = targets
            .iter()
            .filter(|target| !target.public)
            .partition(|target| target.id == WEB);
        for target in others.into_iter().chain(web) {
            if let Some(service) = self.service_for(target, host) {
                holders.entry(service).or_insert(target);
            }
        }
        holders
    }

    /// One pass; `beat` after each command, which may each take seconds.
    pub(crate) fn pass(&mut self, targets: &[Target], beat: &dyn Fn()) -> Value {
        let node = self
            .tailscale(&["status", "--json", "--peers=false"])
            .and_then(|raw| {
                let value: Value = serde_json::from_str(&raw).context("Parse tailscale status")?;
                let host = value["Self"]["DNSName"]
                    .as_str()
                    .unwrap_or_default()
                    .trim_end_matches('.')
                    .to_owned();
                ensure!(!host.is_empty(), "this machine has no tailnet name");
                let tags: Vec<String> = value["Self"]["Tags"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|tag| tag.as_str().map(str::to_owned))
                    .collect();
                Ok((host, tags))
            });
        beat();
        let status = self
            .tailscale(&["serve", "status", "--json"])
            .and_then(|raw| parse_status(&raw));
        beat();
        let (status, node) = match (status, node) {
            (Ok(status), Ok(node)) => (status, node),
            (status, node) => {
                let error = status
                    .err()
                    .or(node.err())
                    .map(|e| format!("{e:#}"))
                    .unwrap_or_default();
                // Nothing is known: report every target unserved, and change nothing.
                return json!({
                    "node": {"error": error},
                    "targets": targets.iter().map(|t| json!({
                        "id": t.id, "port": t.port, "port_state": "unknown",
                        "port_error": error, "state": "off"})).collect::<Vec<_>>(),
                });
            }
        };
        let (host, tags) = node;
        let suffix = host.split_once('.').map(|(_, rest)| rest.to_owned());
        let before = serde_json::to_value(&self.owned).ok();
        let holders = self.holders(targets, &host);
        let mut refused = BTreeSet::new();
        let mut reported = Vec::new();
        let mut wanted_ports = BTreeSet::new();
        let mut wanted_services = BTreeSet::new();
        let mut wanted_public = BTreeSet::new();
        for target in targets {
            if target.public {
                if let Some(path) = &target.path {
                    wanted_public.insert(path.clone());
                }
                reported.push(self.serve_public(target, &status, &host, beat));
                continue;
            }
            let proxy = format!("http://127.0.0.1:{}", target.port);
            wanted_ports.insert(target.port);
            let mut entry = json!({"id": target.id, "port": target.port});
            match status.proxies.get(&target.port) {
                Some(served) if *served == proxy => {
                    self.owned.ports.insert(target.port);
                    entry["port_state"] = json!("served");
                }
                Some(served) => {
                    entry["port_state"] = json!("taken");
                    entry["port_error"] = json!(format!("served to {served}"));
                }
                None if status.ports.contains(&target.port) => {
                    entry["port_state"] = json!("taken");
                    entry["port_error"] = json!("served as something else");
                }
                None => {
                    let port = format!("--https={}", target.port);
                    match self.tailscale(&["serve", "--bg", &port, &proxy]) {
                        Ok(_) => {
                            self.owned.ports.insert(target.port);
                            entry["port_state"] = json!("served");
                        }
                        Err(error) => {
                            entry["port_state"] = json!("failed");
                            entry["port_error"] = json!(format!("{error:#}"));
                        }
                    }
                    beat();
                }
            }
            let Some(service) = self.service_for(target, &host) else {
                entry["state"] = json!("off");
                reported.push(entry);
                continue;
            };
            wanted_services.insert(service.clone());
            entry["service"] = json!(service);
            if let Some(holder) = holders
                .get(&service)
                .filter(|holder| holder.id != target.id)
            {
                let error = format!(
                    "it is the name of {} on this machine; give {} another in [plugins.tailscale] {}",
                    holder.words(),
                    target.words(),
                    target.key()
                );
                let said = format!("{service} is not served to {}: {error}", target.words());
                if !self.refused.contains(&said) {
                    eprintln!("vendetta-tailscale: {said}");
                }
                refused.insert(said);
                self.seen.remove(&target.id);
                entry["state"] = json!("unavailable");
                entry["error"] = json!(error);
                reported.push(entry);
                continue;
            }
            let label = service.trim_start_matches("svc:");
            let mut name = suffix.as_ref().map(|suffix| format!("{label}.{suffix}"));
            let served = match status.services.get(&service) {
                _ if tags.is_empty() => Err(
                    "this machine has no tag, and Tailscale Services need a tagged host \
                     (tailscale up --advertise-tags=tag:NAME)"
                        .to_owned(),
                ),
                Some((host, Some(served))) if *served == proxy => {
                    name = host.clone().or(name);
                    self.owned.services.insert(service.clone());
                    Ok(())
                }
                Some((_, Some(served))) if !self.owned.services.contains(&service) => {
                    Err(format!("{service} is already served to {served}"))
                }
                _ => {
                    let result = self
                        .tailscale(&[
                            "serve",
                            &format!("--service={service}"),
                            "--https=443",
                            "--bg",
                            "--yes",
                            &proxy,
                        ])
                        .map_err(|error| format!("{error:#}"));
                    beat();
                    if result.is_ok() {
                        self.owned.services.insert(service.clone());
                    }
                    result.map(|_| ())
                }
            };
            if let Some(name) = &name {
                entry["host"] = json!(name);
            }
            let seen = self.seen.entry(target.id.clone()).or_default();
            match served {
                Err(error) => {
                    *seen = Seen::default();
                    entry["state"] = json!("unavailable");
                    entry["error"] = json!(error);
                }
                Ok(()) => {
                    let answers = name.as_deref().is_some_and(|name| {
                        let answers = self.answers(&format!("https://{name}/"));
                        beat();
                        answers
                    });
                    let seen = self.seen.entry(target.id.clone()).or_default();
                    if answers {
                        *seen = Seen {
                            answering: true,
                            misses: 0,
                            missed: None,
                        };
                    } else if seen.answering
                        && seen.missed.is_none_or(|at| {
                            at.elapsed()
                                >= vendetta_protocol::timer("TAILSCALE_MISS_SPACING", MISS_SPACING)
                        })
                    {
                        seen.misses += 1;
                        seen.missed = Some(Instant::now());
                        if seen.misses >= MISSES {
                            *seen = Seen::default();
                        }
                    }
                    entry["state"] = json!(if seen.answering {
                        "answering"
                    } else {
                        "waiting"
                    });
                }
            }
            reported.push(entry);
        }
        self.refused = refused;
        // What it made for targets that are gone: only while it still is what it made.
        for service in self
            .owned
            .services
            .difference(&wanted_services)
            .cloned()
            .collect::<Vec<_>>()
        {
            match self.tailscale(&["serve", "clear", &service]) {
                Ok(_) => {
                    self.owned.services.remove(&service);
                }
                Err(error) => eprintln!("vendetta-tailscale: clear {service}: {error:#}"),
            }
            beat();
        }
        for port in self
            .owned
            .ports
            .difference(&wanted_ports)
            .copied()
            .collect::<Vec<_>>()
        {
            let ours = status.proxies.get(&port) == Some(&format!("http://127.0.0.1:{port}"));
            if ours {
                let flag = format!("--https={port}");
                if let Err(error) = self.tailscale(&["serve", &flag, "off"]) {
                    eprintln!("vendetta-tailscale: stop serving {port}: {error:#}");
                    beat();
                    continue;
                }
                beat();
            }
            self.owned.ports.remove(&port);
        }
        for path in self
            .owned
            .public
            .difference(&wanted_public)
            .cloned()
            .collect::<Vec<_>>()
        {
            let ours = status
                .handlers
                .get(&PUBLIC_PORT)
                .and_then(|paths| paths.get(&path))
                .is_some_and(|proxy| proxy.starts_with("http://127.0.0.1:"));
            if ours {
                let flag = format!("--https={PUBLIC_PORT}");
                let off = self.tailscale(&["funnel", &flag, "--set-path", &path, "off"]);
                beat();
                if let Err(error) = off {
                    eprintln!("vendetta-tailscale: stop publishing {path}: {error:#}");
                    continue;
                }
            }
            self.owned.public.remove(&path);
        }
        self.seen
            .retain(|id, _| targets.iter().any(|target| target.id == *id));
        if serde_json::to_value(&self.owned).ok() != before {
            self.save();
        }
        json!({
            "node": {"host": host, "tags": tags, "ports": status.ports},
            "targets": reported,
        })
    }

    /// A public target: its path on [`PUBLIC_PORT`] with Funnel, unless that
    /// port serves anything else, which Funnel would publish too.
    fn serve_public(
        &mut self,
        target: &Target,
        status: &Status,
        host: &str,
        beat: &dyn Fn(),
    ) -> Value {
        let mut entry = json!({"id": target.id, "port": target.port});
        let Some(path) = target.path.as_deref() else {
            entry["port_state"] = json!("failed");
            entry["port_error"] = json!("no path");
            entry["state"] = json!("off");
            return entry;
        };
        let proxy = format!("http://127.0.0.1:{}{path}", target.port);
        let paths = status.handlers.get(&PUBLIC_PORT);
        let others = paths.into_iter().flatten().find(|(other, _)| {
            other.as_str() != path && !self.owned.public.contains(other.as_str())
        });
        let held = paths.and_then(|paths| paths.get(path));
        let taken = match (held, others) {
            (Some(served), _) if *served != proxy => Some(format!("{path} is served to {served}")),
            (_, Some((other, _))) => Some(format!(
                "port {PUBLIC_PORT} also serves {other}, which Funnel would publish"
            )),
            _ if paths.is_none() && status.ports.contains(&PUBLIC_PORT) => {
                Some(format!("port {PUBLIC_PORT} is served as something else"))
            }
            _ => None,
        };
        if let Some(taken) = taken {
            entry["port_state"] = json!("taken");
            entry["port_error"] = json!(taken);
            entry["state"] = json!("off");
            return entry;
        }
        if held.is_none() || !status.funnel.contains(&PUBLIC_PORT) {
            let flag = format!("--https={PUBLIC_PORT}");
            let result = self.tailscale(&["funnel", "--bg", &flag, "--set-path", path, &proxy]);
            beat();
            if let Err(error) = result {
                entry["port_state"] = json!("failed");
                entry["port_error"] = json!(format!("{error:#}"));
                entry["state"] = json!("unavailable");
                entry["error"] = json!(format!("{error:#}"));
                return entry;
            }
        }
        self.owned.public.insert(path.to_owned());
        entry["port_state"] = json!("served");
        let answers = self.answers(&format!("https://{host}:{PUBLIC_PORT}{path}"));
        beat();
        entry["state"] = json!(if answers { "answering" } else { "waiting" });
        entry
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_names_node_ports_and_services() {
        let status = parse_status(
            r#"{"TCP":{"443":{"HTTPS":true},"8744":{"HTTPS":true}},
               "Web":{"arch.t.ts.net:8744":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:8744"}}},
                      "arch.t.ts.net:443":{"Handlers":{"/fermata/":{"Path":"/x"}}}},
               "Services":{"svc:vendetta-ana":{"TCP":{"443":{"HTTPS":true}},
                 "Web":{"vendetta-ana.t.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:8744"}}}}}}}"#,
        )
        .unwrap();
        assert_eq!(status.ports, BTreeSet::from([443, 8744]));
        assert_eq!(status.proxies.get(&8744).unwrap(), "http://127.0.0.1:8744");
        assert!(!status.proxies.contains_key(&443));
        assert_eq!(
            status.services["svc:vendetta-ana"],
            (
                Some("vendetta-ana.t.ts.net".into()),
                Some("http://127.0.0.1:8744".into())
            )
        );
        assert!(parse_status("").unwrap().services.is_empty());
    }

    #[test]
    fn status_names_each_paths_proxy_and_funnel() {
        let status = parse_status(
            r#"{"TCP":{"8443":{"HTTPS":true}},
               "Web":{"arch.t.ts.net:8443":{"Handlers":{
                 "/voice":{"Proxy":"http://127.0.0.1:8749/voice"},"/files":{"Path":"/srv"}}}},
               "AllowFunnel":{"arch.t.ts.net:8443":true,"arch.t.ts.net:10000":false}}"#,
        )
        .unwrap();
        let paths = &status.handlers[&PUBLIC_PORT];
        assert_eq!(paths["/voice"], "http://127.0.0.1:8749/voice");
        assert_eq!(paths["/files"], "");
        assert!(!status.proxies.contains_key(&PUBLIC_PORT));
        assert_eq!(status.funnel, BTreeSet::from([PUBLIC_PORT]));
    }

    #[test]
    fn service_names_are_dns_labels() {
        assert_eq!(
            service_name("vendetta-", "ana_b").as_deref(),
            Some("svc:vendetta-ana-b")
        );
        assert_eq!(
            service_name("", "vendetta").as_deref(),
            Some("svc:vendetta")
        );
        assert_eq!(service_name("", ""), None);
        assert_eq!(service_name("vendetta-", "ana-"), None);
        assert_eq!(service_name("", "Ana"), None);
        assert_eq!(service_name("x", &"a".repeat(63)), None);
    }

    #[test]
    fn default_names_follow_the_node() {
        let mut settings = Settings::default();
        let admin = Target {
            id: "admin".into(),
            instance: None,
            port: 8743,
            path: None,
            public: false,
        };
        let ana = Target {
            id: "instance:ana".into(),
            instance: Some("ana".into()),
            port: 8744,
            path: None,
            public: false,
        };
        let server = Server::new(&settings, PathBuf::from("/nonexistent/owned.json"));
        assert_eq!(
            server.service_for(&admin, "arch.t.ts.net").as_deref(),
            Some("svc:vendetta-arch")
        );
        assert_eq!(
            server.service_for(&ana, "arch.t.ts.net").as_deref(),
            Some("svc:vendetta-arch-ana")
        );
        settings.admin = Some("vendetta".into());
        settings.prefix = Some(String::new());
        let server = Server::new(&settings, PathBuf::from("/nonexistent/owned.json"));
        assert_eq!(
            server.service_for(&admin, "arch.t.ts.net").as_deref(),
            Some("svc:vendetta")
        );
        assert_eq!(server.service_for(&ana, "arch.t.ts.net"), None);
        let coordinator = Target {
            id: COORDINATOR.into(),
            instance: None,
            port: 8760,
            path: None,
            public: false,
        };
        assert_eq!(
            server.service_for(&coordinator, "arch.t.ts.net").as_deref(),
            Some("svc:vendetta-coordinator")
        );
        let app = Target {
            id: COORDINATOR_APP.into(),
            instance: None,
            port: 8743,
            path: None,
            public: false,
        };
        assert_eq!(
            server.service_for(&app, "arch.t.ts.net").as_deref(),
            Some("svc:vendetta-coordinator-app")
        );
        settings.coordinator = Some("fleet".into());
        let server = Server::new(&settings, PathBuf::from("/nonexistent/owned.json"));
        assert_eq!(
            server.service_for(&coordinator, "arch.t.ts.net").as_deref(),
            Some("svc:fleet")
        );
        assert_eq!(
            server.service_for(&app, "arch.t.ts.net").as_deref(),
            Some("svc:fleet-app")
        );
        let web = Target {
            id: WEB.into(),
            instance: None,
            port: 8742,
            path: None,
            public: false,
        };
        for (name, service) in [("vendetta-web", Some("svc:vendetta-web")), ("", None)] {
            settings.web = Some(name.into());
            let server = Server::new(&settings, PathBuf::from("/nonexistent/owned.json"));
            assert_eq!(
                server.service_for(&web, "arch.t.ts.net").as_deref(),
                service
            );
        }
        settings.coordinator = Some(String::new());
        let server = Server::new(&settings, PathBuf::from("/nonexistent/owned.json"));
        assert_eq!(server.service_for(&coordinator, "arch.t.ts.net"), None);
    }

    #[test]
    fn a_name_in_use_is_refused_to_another_target() {
        let folder = tempfile::tempdir().unwrap();
        let (script, calls) = (folder.path().join("tailscale"), folder.path().join("calls"));
        // Serves nothing yet, and says it did what it is asked.
        std::fs::write(
            &script,
            format!(
                "case \"$*\" in\n\
                 'status '*) echo '{{\"Self\":{{\"DNSName\":\"arch.t.ts.net.\",\"Tags\":[\"tag:server\"]}}}}';;\n\
                 'serve status --json') echo '{{}}';;\n\
                 *) echo \"$*\" >> '{}';;\nesac\n",
                calls.display()
            ),
        )
        .unwrap();
        let settings = Settings {
            admin: Some("vendetta".into()),
            web: Some("vendetta".into()),
            tailscale: vec!["sh".into(), script.display().to_string()],
            curl: "false".into(),
            ..Settings::default()
        };
        let target = |id: &str, port| Target {
            id: id.into(),
            instance: None,
            port,
            path: None,
            public: false,
        };
        let mut server = Server::new(&settings, folder.path().join("state/owned.json"));
        // Whichever is listed first, the app in use keeps its name, pass after pass.
        for targets in [
            [target("admin", 8743), target(WEB, 8742)],
            [target(WEB, 8742), target("admin", 8743)],
        ] {
            let report = server.pass(&targets, &|| ());
            let of = |id: &str| {
                let targets = report["targets"].as_array().unwrap();
                targets.iter().find(|t| t["id"] == id).unwrap().clone()
            };
            assert_eq!(of("admin")["state"], "waiting");
            assert_eq!(of(WEB)["port_state"], "served");
            assert_eq!(of(WEB)["state"], "unavailable");
            assert_eq!(
                of(WEB)["error"],
                "it is the name of your app on this machine; give vendetta-web another in \
                 [plugins.tailscale] web"
            );
        }
        let calls = std::fs::read_to_string(calls).unwrap();
        let named: Vec<_> = calls.lines().filter(|c| c.contains("--service=")).collect();
        assert_eq!(named.len(), 2, "{calls}");
        assert!(
            named
                .iter()
                .all(|call| call.contains("svc:vendetta ") && call.ends_with(":8743")),
            "{calls}"
        );
        assert!(!calls.contains("clear"), "{calls}");
    }

    #[test]
    fn output_past_a_pipe_buffer_never_blocks() {
        let big = output(&[
            "sh".into(),
            "-c".into(),
            "head -c 300000 /dev/zero | tr '\\0' a; echo said >&2".into(),
        ])
        .unwrap();
        assert_eq!(big.len(), 300_000);
    }

    #[test]
    fn a_hung_command_fails_within_its_limit() {
        let error = output(&["false".into()]).unwrap_err();
        assert_eq!(format!("{error:#}"), "no output");
        assert_eq!(output(&["echo".into(), "hi".into()]).unwrap(), "hi\n");
    }
}
