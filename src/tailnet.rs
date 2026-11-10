//! The worker's half of the Tailscale plugin: the addresses it serves (the
//! admin's app endpoint and each instance's, by port), the status it reports,
//! and each address's switch to its own tailnet name once that name answers.
//! The plugin alone runs `tailscale`; without it, nothing here acts.

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// The plugin's name in `[plugins.*]`.
pub const PLUGIN: &str = "tailscale";
/// Where the owner approves a service's host.
pub const ADMIN_CONSOLE: &str = "https://login.tailscale.com/admin/services";

/// One app endpoint the plugin serves: on its port, and at its own name.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Target {
    /// `admin`, or `instance:NAME`.
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    pub port: u16,
}

/// The admin's own endpoint port, from `[plugins.messaging.app] listen`.
fn admin_port(config: &toml::Table) -> Option<u16> {
    let messaging = config.get("plugins")?.get("messaging")?;
    if messaging.get("enabled").and_then(toml::Value::as_bool) == Some(false) {
        return None;
    }
    messaging
        .get("app")?
        .get("listen")?
        .as_str()?
        .rsplit(':')
        .next()?
        .parse()
        .ok()
}

fn config_table(path: Option<&Path>) -> Option<toml::Table> {
    toml::from_str(&std::fs::read_to_string(path?).ok()?).ok()
}

/// The admin's endpoint, then every instance not being removed.
pub fn current_targets() -> Result<Vec<Target>> {
    let mut targets = Vec::new();
    let path = crate::config::path(crate::master_start::config_path().map(Path::to_owned))?;
    if let Some(port) = config_table(path.as_deref()).as_ref().and_then(admin_port) {
        targets.push(Target {
            id: "admin".into(),
            instance: None,
            port,
        });
    }
    let state = muxscope_protocol::state_directory();
    for instance in crate::instances::registry::Store::peek(&state)?.instances {
        if instance.state == crate::instances::registry::State::Removing {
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

pub fn targets_value() -> Result<Value> {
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

/// The plugin's report, kept until the next. Returns whether it changed.
pub fn report(report: Value) -> Result<bool> {
    ensure!(valid(&report), "tailscale_report takes {{node, targets}}");
    let mut kept = reports().lock().unwrap();
    let changed = kept.as_ref() != Some(&report);
    *kept = Some(report.clone());
    drop(kept);
    std::thread::Builder::new()
        .name("tailnet-follow".into())
        .spawn(move || {
            if let Err(error) = follow(&report) {
                eprintln!("Tailnet addresses: {error:#}");
            }
        })?;
    Ok(changed)
}

/// The plugin ended: its report goes with it.
pub fn forget() -> bool {
    reports().lock().unwrap().take().is_some()
}

/// `tailnet`: the latest report, each target with its addresses and a
/// sentence for the owner, or that the plugin is not running.
pub fn status() -> Value {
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
pub fn policy(report: &Value) -> Option<String> {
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
pub fn read() -> Option<Value> {
    let client =
        muxscope_protocol::Client::connect(&muxscope_protocol::socket_path().ok()?, "tailnet")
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
pub struct Address {
    /// `wss://NODE:PORT/v1`.
    pub port_url: Option<String>,
    /// `wss://NAME.TAILNET/v1`.
    pub service_url: Option<String>,
    /// The one in use: the name once it answers, else the port.
    pub url: Option<String>,
    pub note: String,
}

fn web(url: &str) -> String {
    muxscope_protocol::web_base(url).unwrap_or_else(|| url.to_owned())
}

pub fn address(node: &Value, target: &Value) -> Address {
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
pub fn switch_to(current: &str, address: &Address) -> Option<String> {
    let wanted = address.url.as_deref()?;
    let ours = [address.port_url.as_deref(), address.service_url.as_deref()];
    (current != wanted && ours.contains(&Some(current))).then(|| wanted.to_owned())
}

/// Every target's address in use: the admin's config and each instance's.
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
            crate::instances::follow_address(name, |current| switch_to(current, &address))
        } else {
            Ok(())
        };
        if let Err(error) = result {
            eprintln!("Tailnet address of {id}: {error:#}");
        }
    }
    Ok(())
}

/// The admin's own `public_url`, in their config, which `app pair` reads.
fn follow_admin(address: &Address) -> Result<()> {
    let Some(path) = crate::config::path(crate::master_start::config_path().map(Path::to_owned))?
    else {
        return Ok(());
    };
    let text = std::fs::read_to_string(&path)?;
    let table: toml::Table = toml::from_str(&text).context("config.toml must parse")?;
    let Some(current) = table
        .get("plugins")
        .and_then(|v| v.get("messaging"))
        .and_then(|v| v.get("app"))
        .and_then(|v| v.get("public_url"))
        .and_then(toml::Value::as_str)
    else {
        return Ok(());
    };
    let Some(url) = switch_to(current, address) else {
        return Ok(());
    };
    let changed = crate::instances::setup::with_public_url(&text, &url)
        .context("No public_url line in [plugins.messaging.app] to change")?;
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(&path)?.permissions().mode() & 0o777
    };
    crate::instances::setup::write_replacing(&path, &changed, mode)?;
    eprintln!("Your app endpoint's public_url is now {url}");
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
            "service": "svc:muxscope-ana", "host": "muxscope-ana.t.ts.net", "state": state})
    }

    #[test]
    fn a_name_is_used_only_once_it_answers() {
        let waiting = address(&node(), &target("waiting"));
        assert_eq!(waiting.url.as_deref(), Some("wss://arch.t.ts.net:8744/v1"));
        assert!(
            waiting.note.starts_with(&format!(
                "muxscope-ana.t.ts.net is waiting for approval. First define svc:muxscope-ana at \
             {ADMIN_CONSOLE} (Advertise, then Define a Service: name muxscope-ana, endpoint \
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
            Some("wss://muxscope-ana.t.ts.net/v1")
        );
        assert!(
            answering
                .note
                .starts_with("Served at https://muxscope-ana.t.ts.net/")
        );
        let off = address(&node(), &target("unavailable"));
        assert_eq!(off.url.as_deref(), Some("wss://arch.t.ts.net:8744/v1"));
    }

    #[test]
    fn the_admins_note_names_its_port_address() {
        let node =
            json!({"host": "arch.example.ts.net", "tags": ["tag:ssh"], "ports": [8743]});
        let admin = json!({"id": "admin", "port": 8743, "port_state": "served",
            "service": "svc:muxscope", "host": "muxscope.example.ts.net", "state": "waiting"});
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
        admin["service"] = json!("svc:muxscope");
        let report = json!({"node": node(), "targets": [target("waiting"), admin,
            {"id": "instance:bo", "port": 8745, "state": "off"}]});
        let snippet = policy(&report).unwrap();
        assert_eq!(
            snippet,
            "\"autoApprovers\": {\n  \"services\": {\n    \"svc:muxscope\": [\"tag:server\"],\n    \"svc:muxscope-ana\": [\"tag:server\"]\n  }\n},\n\"grants\": [\n  {\"src\": [\"autogroup:member\"], \"dst\": [\"svc:muxscope\", \"svc:muxscope-ana\"], \"ip\": [\"tcp:443\"]}\n]"
        );
        let parsed: Value = serde_json::from_str(&format!("{{{snippet}}}")).unwrap();
        assert_eq!(parsed["grants"][0]["dst"][1], "svc:muxscope-ana");
        let mut untagged = report.clone();
        untagged["node"]["tags"] = json!([]);
        assert_eq!(policy(&untagged), None);
    }

    #[test]
    fn switching_stays_between_the_targets_own_addresses() {
        let answering = address(&node(), &target("answering"));
        assert_eq!(
            switch_to("wss://arch.t.ts.net:8744/v1", &answering).as_deref(),
            Some("wss://muxscope-ana.t.ts.net/v1")
        );
        assert_eq!(
            switch_to("wss://muxscope-ana.t.ts.net/v1", &answering),
            None
        );
        assert_eq!(switch_to("wss://elsewhere.example/v1", &answering), None);
        let lost = address(&node(), &target("waiting"));
        assert_eq!(
            switch_to("wss://muxscope-ana.t.ts.net/v1", &lost).as_deref(),
            Some("wss://arch.t.ts.net:8744/v1")
        );
        let mut unserved = target("waiting");
        unserved["port_state"] = json!("taken");
        assert_eq!(
            switch_to(
                "wss://muxscope-ana.t.ts.net/v1",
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
    fn the_admin_port_comes_from_the_messaging_endpoint() {
        let table: toml::Table =
            toml::from_str("[plugins.messaging.app]\nlisten = \"127.0.0.1:8743\"\n").unwrap();
        assert_eq!(admin_port(&table), Some(8743));
        let off: toml::Table = toml::from_str(
            "[plugins.messaging]\nenabled = false\n[plugins.messaging.app]\nlisten = \"127.0.0.1:8743\"\n",
        )
        .unwrap();
        assert_eq!(admin_port(&off), None);
    }
}
