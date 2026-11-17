//! The worker's half of the plugin that exposes (its manifest's `exposes`;
//! Vendetta ships `tailscale`): the addresses it serves (this worker's app
//! endpoint and each instance's, by port), the status it reports, and each
//! address's switch to its own name once that name answers. The plugin alone
//! runs `tailscale` or its like; without it, nothing here acts.
//!
//! The app endpoint is whatever plugin serves the `endpoint` method; the
//! address in use is kept here, in the worker's state (`app-address.json`),
//! never written into anyone's config.

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use vendetta_protocol::services::{ENDPOINT, Endpoint};

/// Where the owner approves a service's host.
pub(super) const ADMIN_CONSOLE: &str = "https://login.tailscale.com/admin/services";
/// Where an app endpoint's address went, in a worker's state directory: the
/// admin's worker writes its own and each person's.
const MOVED: &str = "app-address.json";
/// The last endpoint a plugin served, so its restart keeps the target.
const SERVED: &str = "app-endpoint.json";
/// How long the plugin has to say what endpoint it runs.
const ENDPOINT_DEADLINE: Duration = Duration::from_secs(2);

/// One app endpoint the plugin serves: on its port, and at its own name.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Target {
    /// `admin`, or `instance:NAME`.
    pub(super) id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) instance: Option<String>,
    pub(super) port: u16,
}

/// An address moved from an endpoint's own `public_url`, kept while that
/// `public_url` stays what it was.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Moved {
    pub(crate) from: String,
    pub(crate) url: String,
}

/// The address in use for an endpoint whose own address is `public_url`.
pub(crate) fn in_use(moved: Option<&Moved>, public_url: &str) -> String {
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
    vendetta_protocol::private_state_directory(state)?;
    crate::people::instances::setup::write_replacing(
        &state.join(MOVED),
        &serde_json::to_string(moved)?,
        0o600,
    )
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
    let state = vendetta_protocol::state_directory();
    let path = state.join(SERVED);
    let kept: Option<Served> = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let listed = crate::plugins::services::list();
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
        let answer = crate::plugins::services::call_as_worker(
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
                        Some(served) => vendetta_protocol::private_state_directory(&state)
                            .and_then(|()| {
                                crate::people::instances::setup::write_replacing(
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
    let config = crate::config::load_current().ok()?;
    crate::plugins::enabled_plugins(&config)
        .any(|(name, _)| *name == kept.plugin)
        .then_some(kept.endpoint)
}

/// `app_address`: this worker's app endpoint's address in use and its port,
/// each null without an endpoint.
pub(crate) fn app_address() -> Value {
    let Some(endpoint) = endpoint() else {
        return json!({"url": null, "port": null});
    };
    let moved = read_moved(&vendetta_protocol::state_directory());
    json!({"url": in_use(moved.as_ref(), &endpoint.public_url), "port": endpoint.port()})
}

/// The app endpoint's address in use and its port, asked of this user's
/// worker from any process; nulls without one.
pub(crate) fn ask_app_address() -> (Option<String>, Option<u16>) {
    let answer = vendetta_protocol::socket_path()
        .and_then(|socket| vendetta_protocol::Client::connect(&socket, "app-address"))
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
        });
    }
    let state = vendetta_protocol::state_directory();
    for instance in crate::people::instances::registry::Store::peek(&state)?.instances {
        if instance.state == crate::people::instances::registry::State::Removing {
            continue;
        }
        targets.push(Target {
            id: format!("instance:{}", instance.name),
            instance: Some(instance.name),
            port: instance.port,
        });
    }
    Ok(targets)
}

pub(crate) fn targets_value() -> Result<Value> {
    Ok(json!({ "targets": current_targets()? }))
}

fn reports() -> &'static Mutex<Option<Value>> {
    static REPORT: OnceLock<Mutex<Option<Value>>> = OnceLock::new();
    REPORT.get_or_init(Mutex::default)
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
];

/// A report's shape: the node, and the targets, with only the fields the
/// status shows.
fn valid(report: &Value) -> bool {
    let only = |value: &Value, fields: &[&str]| {
        value
            .as_object()
            .is_some_and(|object| object.keys().all(|key| fields.contains(&key.as_str())))
    };
    report.as_object().is_some_and(|object| object.len() == 2)
        && only(&report["node"], NODE_FIELDS)
        && report["targets"].as_array().is_some_and(|targets| {
            targets.len() <= 1024
                && targets
                    .iter()
                    .all(|target| only(target, TARGET_FIELDS) && target["id"].is_string())
        })
}

/// The plugin's report, kept until the next.
pub(crate) fn report(report: Value) -> Result<()> {
    ensure!(valid(&report), "expose_report takes {{node, targets}}");
    *reports().lock().unwrap() = Some(report.clone());
    std::thread::Builder::new()
        .name("tailnet-follow".into())
        .spawn(move || {
            if let Err(error) = follow(&report) {
                eprintln!("Tailnet addresses: {error:#}");
            }
        })?;
    Ok(())
}

/// The plugin ended: its report goes with it.
pub(crate) fn forget() {
    reports().lock().unwrap().take();
}

/// `tailnet`: the latest report, each target with its addresses and a
/// sentence for the owner, or that the plugin is not running.
pub(crate) fn status() -> Value {
    let Some(mut report) = reports().lock().unwrap().clone() else {
        return json!({"plugin": "unavailable", "node": null, "targets": []});
    };
    let node = report["node"].clone();
    let policy = policy(&report);
    if let Some(targets) = report["targets"].as_array_mut() {
        for target in targets {
            let address = address(&node, target);
            target["port_url"] = json!(address.port_url);
            target["service_url"] = json!(address.service_url);
            target["url"] = json!(address.url);
            target["note"] = json!(address.note);
            if target["state"] == "waiting" {
                target["policy"] = json!(policy);
            }
        }
    }
    report["policy"] = json!(policy);
    report["plugin"] = json!("running");
    report
}

/// The tailnet policy that approves this machine as every current name's host
/// and lets members reach them, to add once: `autoApprovers.services` for
/// each, and one grant. `None` without names or a tag.
pub(super) fn policy(report: &Value) -> Option<String> {
    let tag = report["node"]["tags"]
        .as_array()
        .and_then(|tags| tags.first())
        .and_then(Value::as_str)?;
    let mut services: Vec<&str> = report["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|target| target["service"].as_str())
        .collect();
    services.sort_unstable();
    services.dedup();
    if services.is_empty() {
        return None;
    }
    let quoted = |text: &str| serde_json::to_string(text).unwrap_or_default();
    let approvers: Vec<String> = services
        .iter()
        .map(|service| format!("      {}: [{}]", quoted(service), quoted(tag)))
        .collect();
    let names: Vec<String> = services.iter().map(|service| quoted(service)).collect();
    Some(format!(
        "\"autoApprovers\": {{\n  \"services\": {{\n{}\n  }}\n}},\n\"grants\": [\n  {{\"src\": [\"autogroup:member\"], \"dst\": [{}], \"ip\": [\"tcp:443\"]}}\n]",
        approvers.join(",\n").replace("      ", "    "),
        names.join(", ")
    ))
}

/// The status as a client reads it: from this worker, or `None` without
/// one or without the plugin.
pub(crate) fn read() -> Option<Value> {
    let client =
        vendetta_protocol::Client::connect(&vendetta_protocol::socket_path().ok()?, "tailnet")
            .ok()?;
    let status = client.call("tailnet", json!({})).ok()?;
    (status["plugin"] == "running").then_some(status)
}

/// One target's entry in a status from [`status`] or [`read`].
pub(crate) fn target<'a>(status: &'a Value, id: &str) -> Option<&'a Value> {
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
    pub(crate) url: Option<String>,
    pub(super) note: String,
}

fn web(url: &str) -> String {
    vendetta_protocol::web_base(url).unwrap_or_else(|| url.to_owned())
}

pub(super) fn address(node: &Value, target: &Value) -> Address {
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
    let note = match target["state"].as_str() {
        Some("answering") => format!(
            "Served at {}{}",
            service_url.as_deref().map(web).unwrap_or_default(),
            port_url
                .as_deref()
                .map(|url| format!("; the port address {} keeps working.", web(url)))
                .unwrap_or_else(|| ".".into())
        ),
        // A Service is defined by an admin before any host's advertisement of it
        // shows for approval (tailscale.com/kb/1552).
        Some("waiting") => format!(
            "{name} is waiting for approval. First define {service} at {ADMIN_CONSOLE} \
             (Advertise, then Define a Service: name {bare}, endpoint tcp:443). Then approve \
             {machine} as its host there, or, once for every name, add the policy snippet to \
             the tailnet policy.{until}",
            bare = service.trim_start_matches("svc:"),
            machine = node_host
                .and_then(|host| host.split('.').next())
                .unwrap_or("this machine"),
        ),
        Some("unavailable") => format!(
            "{} cannot be served: {}.{until}",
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
    };
    Address {
        port_url,
        service_url,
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
    static FOLLOWING: Mutex<()> = Mutex::new(());
    let _one = FOLLOWING.lock().unwrap();
    let node = &report["node"];
    for target in report["targets"].as_array().into_iter().flatten() {
        let address = address(node, target);
        let id = target["id"].as_str().unwrap_or_default();
        let result = if id == "admin" {
            follow_admin(&address)
        } else if let Some(name) = id.strip_prefix("instance:") {
            crate::people::instances::follow_address(name, |current| switch_to(current, &address))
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
    let state = vendetta_protocol::state_directory();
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

    #[test]
    fn a_name_is_used_only_once_it_answers() {
        let waiting = address(&node(), &target("waiting"));
        assert_eq!(waiting.url.as_deref(), Some("wss://arch.t.ts.net:8744/v1"));
        assert!(
            waiting.note.starts_with(&format!(
                "vendetta-ana.t.ts.net is waiting for approval. First define svc:vendetta-ana at \
             {ADMIN_CONSOLE} (Advertise, then Define a Service: name vendetta-ana, endpoint \
             tcp:443). Then approve arch as its host there, or, once for every name, add the \
             policy snippet to the tailnet policy."
            )),
            "{}",
            waiting.note
        );
        assert!(waiting.note.contains("https://arch.t.ts.net:8744/"));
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
    fn one_policy_snippet_covers_every_name() {
        let mut admin = target("answering");
        admin["id"] = json!("admin");
        admin["service"] = json!("svc:vendetta");
        let report = json!({"node": node(), "targets": [target("waiting"), admin,
            {"id": "instance:bo", "port": 8745, "state": "off"}]});
        let snippet = policy(&report).unwrap();
        assert_eq!(
            snippet,
            "\"autoApprovers\": {\n  \"services\": {\n    \"svc:vendetta\": [\"tag:server\"],\n    \"svc:vendetta-ana\": [\"tag:server\"]\n  }\n},\n\"grants\": [\n  {\"src\": [\"autogroup:member\"], \"dst\": [\"svc:vendetta\", \"svc:vendetta-ana\"], \"ip\": [\"tcp:443\"]}\n]"
        );
        let parsed: Value = serde_json::from_str(&format!("{{{snippet}}}")).unwrap();
        assert_eq!(parsed["grants"][0]["dst"][1], "svc:vendetta-ana");
        let mut untagged = report.clone();
        untagged["node"]["tags"] = json!([]);
        assert_eq!(policy(&untagged), None);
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
        let root = crate::test_support::tempdir().unwrap();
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
