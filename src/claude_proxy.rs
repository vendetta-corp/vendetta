//! The worker's half of the Claude proxy: which targets it serves (each of
//! the admin's machines, and each person's machines once their link reports
//! them or asks), and the status the plugin reports, read
//! by the apps and `vendetta claude-proxy status`. Never a token: the plugin
//! alone reads the admin's login.
//!
//! Beneath it, what the admin shares besides the login
//! (plugins/claude-proxy/AGENTS.md): skills and MCP servers picked one by one
//! (`shared_tools`), a person's or machine's side of them (`shared_reload`), and
//! the MCP server a target's Claude starts for a shared server (`mcp_bridge`).

pub(crate) mod mcp_bridge;
pub(crate) mod shared_reload;
pub(crate) mod shared_tools;

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

/// Where a machine sees its target's folder.
pub const MOUNT: &str = "/run/vendetta-claude";
/// The `vendetta` a machine's processes run, which runs the MCP bridge there.
pub const MACHINE_BRIDGE: &str = "/usr/local/bin/vendetta";
pub const SOCKET: &str = "claude.sock";
/// The folder of what the admin shares, in each target.
pub const SHARED: &str = "shared";
/// What Claude runs with in a target: its native socket mode.
pub const PLACEHOLDER: &str = "ssh-placeholder";
/// Token mode: the forwarder's loopback address inside a machine, and the
/// constant token Claude sends it (the socket names the target).
pub const FORWARD: &str = "127.0.0.1:47111";
pub const TOKEN_MODE_TOKEN: &str = "vendetta-proxy";

/// `vendetta claude-forward`: token mode's forwarder inside a machine, from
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

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Target {
    pub id: String,
    pub kind: &'static str,
    pub instance: Option<String>,
    pub machine: Option<String>,
    pub dir: PathBuf,
    /// `dir` as the target's processes see it: [`MOUNT`] in a machine.
    pub inside: PathBuf,
    /// Whether it gets the admin's Claude login, git login, or both.
    pub claude: bool,
    pub git: bool,
    /// The admin's skills and MCP servers picked for it.
    pub shared: crate::claude_proxy::shared_tools::Set,
    /// The `vendetta` its processes run, for the MCP bridge.
    pub bridge: Option<PathBuf>,
}

/// A person the proxy serves: their name, which logins they take, and what
/// is shared with them.
#[derive(Clone, Debug, PartialEq)]
pub struct Served {
    pub name: String,
    pub claude: bool,
    pub git: bool,
    pub shared: crate::claude_proxy::shared_tools::Set,
}

/// An admin machine's target folder: `<state>/machines/NAME/claude`.
pub fn machine_dir(machine_directory: &Path) -> PathBuf {
    machine_directory.join("claude")
}

/// A person's machine's target folder, in the admin's state directory.
pub fn person_machine_dir(person: &str, machine: &str) -> PathBuf {
    crate::people::person::machine_target(
        &crate::people::person::root(&vendetta_protocol::state_directory(), person),
        machine,
    )
}

/// A machine's target folder on this side: the admin's under its machine
/// folder; a person's in their folder, when they take the admin's Claude or
/// git login (one with both their own has none).
pub fn machine_target_dir(machine_directory: &Path, machine: &str) -> Option<PathBuf> {
    let Some(person) = crate::people::person::current() else {
        return Some(machine_dir(machine_directory));
    };
    let modes = crate::people::instances::setup::shared(&vendetta_protocol::state_directory())?;
    use crate::people::instances::registry::Mode;
    (modes.claude == Mode::Proxy || modes.git == Mode::Proxy)
        .then(|| person.machine_target(machine))
}

/// Whether a person's machines run their own Claude login.
pub fn own_claude() -> bool {
    crate::people::person::current().is_some()
        && crate::people::instances::setup::shared(&vendetta_protocol::state_directory())
            .is_none_or(|modes| modes.claude == crate::people::instances::registry::Mode::Own)
}

/// Before a machine runs or starts: its target folder exists (Docker would
/// make a missing bind source as root), and the proxy's socket, within
/// `wait`. A socket that has not come yet is no failure: Claude retries.
pub fn prepare_machine(dir: &Path, admin: bool, wait: std::time::Duration) -> Result<bool> {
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
    let deadline = std::time::Instant::now() + wait;
    loop {
        if dir.join(SOCKET).exists() {
            return Ok(true);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Each person's machines, as their link last reported them.
type Reported = BTreeMap<String, Vec<String>>;

/// Each person's machines: those their link last listed, and those they
/// asked for (`claude_target`) before the container exists.
#[derive(Default)]
struct PersonMachines {
    listed: Reported,
    requested: Reported,
}

/// A person has at most this many machine targets, listed and requested
/// together.
const MAX_PERSON_MACHINES: usize = 16;

fn person_machines() -> &'static Mutex<PersonMachines> {
    static MACHINES: OnceLock<Mutex<PersonMachines>> = OnceLock::new();
    MACHINES.get_or_init(Mutex::default)
}

fn merged(known: &PersonMachines) -> Reported {
    let mut merged = known.listed.clone();
    for (person, machines) in &known.requested {
        let entry = merged.entry(person.clone()).or_default();
        entry.extend(machines.iter().cloned());
        entry.sort();
        entry.dedup();
    }
    merged
}

/// The admin's link's listing of one person's machines. A requested
/// machine that is listed is no longer only requested. Returns whether the
/// targets changed, so the caller publishes `proxy_targets`.
pub fn set_instance_machines(person: &str, mut machines: Vec<String>) -> bool {
    machines.retain(|machine| vendetta_protocol::valid_machine_name(machine));
    machines.sort();
    machines.dedup();
    machines.truncate(MAX_PERSON_MACHINES);
    let mut known = person_machines().lock().unwrap();
    let before = merged(&known);
    if let Some(requested) = known.requested.get_mut(person) {
        requested.retain(|machine| !machines.contains(machine));
    }
    known.listed.insert(person.to_owned(), machines);
    merged(&known) != before
}

/// A person asks for their machine's target before the container exists
/// (the peer method `claude_target`, on their own socket). Returns the
/// target's folder, and whether the targets changed.
pub fn request_instance_machine(person: &str, machine: &str) -> Result<(PathBuf, bool)> {
    anyhow::ensure!(
        vendetta_protocol::valid_machine_name(machine),
        "claude_target: {machine:?} is not a machine name"
    );
    let mut known = person_machines().lock().unwrap();
    let before = merged(&known);
    let total = before.get(person).map_or(0, Vec::len);
    let already = before
        .get(person)
        .is_some_and(|machines| machines.iter().any(|name| name == machine));
    if !already {
        anyhow::ensure!(
            total < MAX_PERSON_MACHINES,
            "claude_target: a person has at most {MAX_PERSON_MACHINES} machines"
        );
        known
            .requested
            .entry(person.to_owned())
            .or_default()
            .push(machine.to_owned());
    }
    let changed = merged(&known) != before;
    Ok((person_machine_dir(person, machine), changed))
}

/// Every target, from the machines, the registry's people, and their
/// reported machines. A person with their own Claude and git and nothing
/// shared has none.
pub fn targets(
    machines: &[(String, PathBuf)],
    machines_shared: &crate::claude_proxy::shared_tools::Set,
    people: &[Served],
    reported: &Reported,
) -> Vec<Target> {
    let mut targets = Vec::new();
    for (name, directory) in machines {
        targets.push(Target {
            id: format!("machine:{name}"),
            kind: "machine",
            instance: None,
            machine: Some(name.clone()),
            dir: machine_dir(directory),
            inside: MOUNT.into(),
            claude: true,
            git: true,
            shared: machines_shared.clone(),
            bridge: Some(MACHINE_BRIDGE.into()),
        });
    }
    for served in people {
        let person = &served.name;
        for machine in reported.get(person).into_iter().flatten() {
            targets.push(Target {
                id: format!("instance:{person}/machine:{machine}"),
                kind: "machine",
                instance: Some(person.clone()),
                machine: Some(machine.clone()),
                dir: person_machine_dir(person, machine),
                inside: MOUNT.into(),
                claude: served.claude,
                git: served.git,
                shared: served.shared.clone(),
                bridge: Some(MACHINE_BRIDGE.into()),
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
    let settings = match crate::people::machines::link::links() {
        Some(links) => links.settings()?,
        None => crate::people::machines::settings(None)?,
    };
    let machines = settings
        .projects
        .keys()
        .filter_map(|name| {
            crate::people::machines::Machine::new(&settings, name, &state)
                .ok()
                .map(|machine| (name.clone(), machine.directory))
        })
        .collect::<Vec<_>>();
    let people = served_people(&state)?;
    let reported = merged(&person_machines().lock().unwrap());
    let machines_shared =
        crate::claude_proxy::shared_tools::picked_for(crate::claude_proxy::shared_tools::MACHINES);
    let mut targets = targets(&machines, &machines_shared, &people, &reported);
    // A machine's own skill or server of a name wins: a person has their own only there.
    for target in &mut targets {
        if let Some(machine) = &target.machine {
            let person = target
                .instance
                .as_deref()
                .unwrap_or(crate::claude_proxy::shared_tools::MACHINES);
            target.shared = crate::claude_proxy::shared_tools::without_machine_clashes(
                &target.shared,
                person,
                machine,
            );
        }
    }
    Ok(targets)
}

/// The people the proxy serves: this registry's ready ones that use the
/// admin's Claude or git login, or have something shared.
fn served_people(state: &Path) -> Result<Vec<Served>> {
    Ok(crate::people::instances::registry::Store::peek(state)?
        .instances
        .into_iter()
        .filter(|instance| instance.state == crate::people::instances::registry::State::Ready)
        .map(|instance| Served {
            claude: instance.claude == crate::people::instances::registry::Claude::Proxy,
            git: instance.git == crate::people::instances::registry::Git::Proxy,
            shared: crate::claude_proxy::shared_tools::picked_for(&instance.name),
            name: instance.name,
        })
        .filter(|served| served.claude || served.git || !served.shared.is_empty())
        .collect())
}

pub fn targets_value() -> Result<Value> {
    Ok(json!({ "targets": current_targets()? }))
}

fn reports() -> &'static Mutex<Option<Value>> {
    static REPORT: OnceLock<Mutex<Option<Value>>> = OnceLock::new();
    REPORT.get_or_init(Mutex::default)
}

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
                "present" | "expires_ms" | "refreshed_ms" | "refresh" | "git"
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
                                | "machine"
                                | "state"
                                | "last_used_ms"
                                | "requests"
                                | "input_tokens"
                                | "output_tokens"
                                | "error"
                                | "git_requests"
                                | "git_refused"
                                | "git_last_used_ms"
                                | "mcp_in_use"
                        )
                    }) && target.get("mcp_in_use").is_none_or(|in_use| {
                        in_use.as_object().is_some_and(|counts| {
                            counts.len() <= 256 && counts.values().all(Value::is_u64)
                        })
                    })
                })
            })
    });
    object.len() == 2 && source_ok && targets_ok
}

/// The plugin's report, kept until the next. Returns whether it changed.
pub fn report(report: Value) -> Result<bool> {
    anyhow::ensure!(valid(&report), "proxy_report takes {{source, targets}}");
    let mut kept = reports().lock().unwrap();
    let changed = kept.as_ref() != Some(&report);
    *kept = Some(report);
    Ok(changed)
}

/// The plugin ended: its report goes with it.
pub fn forget() -> bool {
    reports().lock().unwrap().take().is_some()
}

/// How many Claude sessions use each shared server now, summed over a
/// person's targets (their host and machines), or over the admin's own
/// machines for [`crate::claude_proxy::shared_tools::MACHINES`].
pub fn mcp_in_use(person: &str) -> std::collections::BTreeMap<String, u64> {
    let report = reports().lock().unwrap();
    report
        .as_ref()
        .map(|report| in_use_of(report, person))
        .unwrap_or_default()
}

fn in_use_of(report: &Value, person: &str) -> std::collections::BTreeMap<String, u64> {
    let mut counts = std::collections::BTreeMap::new();
    let targets = report["targets"].as_array().into_iter().flatten();
    for target in targets {
        let owner = target["instance"]
            .as_str()
            .unwrap_or(crate::claude_proxy::shared_tools::MACHINES);
        if owner != person {
            continue;
        }
        for (name, count) in target["mcp_in_use"].as_object().into_iter().flatten() {
            *counts.entry(name.clone()).or_default() += count.as_u64().unwrap_or(0);
        }
    }
    counts
}

/// Every person's in-use counts, to tell when People should hear of them.
pub fn mcp_in_use_all() -> Value {
    let report = reports().lock().unwrap();
    json!(
        report
            .as_ref()
            .and_then(|report| report["targets"].as_array())
            .into_iter()
            .flatten()
            .map(|target| json!([target["id"], target["mcp_in_use"]]))
            .collect::<Vec<_>>()
    )
}

/// `claude_login`: the latest report, or that the plugin is not running.
pub fn status() -> Value {
    match reports().lock().unwrap().clone() {
        Some(mut report) => {
            report["plugin"] = json!("running");
            report
        }
        None => json!({"source": null, "targets": [], "plugin": "unavailable"}),
    }
}

/// `vendetta claude-proxy status [--json]`.
pub fn status_command(json_output: bool) -> Result<()> {
    let client = vendetta_protocol::Client::connect(
        &vendetta_protocol::socket_path()?,
        "claude-proxy-status",
    )
    .context("The worker is not running: vendetta notify start")?;
    let status = client.call("claude_login", json!({}))?;
    if json_output {
        println!("{}", serde_json::to_string_pretty(&status)?);
        return Ok(());
    }
    print!("{}", describe(&status, now_ms()));
    Ok(())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn ago(now: u64, then: u64) -> String {
    let seconds = now.saturating_sub(then) / 1000;
    match seconds {
        0..60 => format!("{seconds}s ago"),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86400 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86400),
    }
}

/// The status as text: the login, then one line per target.
pub fn describe(status: &Value, now: u64) -> String {
    let mut out = String::new();
    if status["plugin"] == "unavailable" {
        out.push_str(
            "The Claude proxy is not running: add [plugins.claude-proxy] and restart the worker.\n",
        );
        return out;
    }
    let source = &status["source"];
    if source["present"] == true {
        match source["expires_ms"].as_u64() {
            Some(expires) if expires > now => out.push_str(&format!(
                "Claude login: present, expires in {}m",
                (expires - now) / 60_000
            )),
            Some(_) => out.push_str("Claude login: present, expired"),
            None => out.push_str("Claude login: present"),
        }
    } else {
        out.push_str("Claude login: none (run /login in Claude)");
    }
    if let Some(refresh) = source["refresh"].as_str() {
        out.push_str(&format!("; last refresh {refresh}"));
        if let Some(at) = source["refreshed_ms"].as_u64() {
            out.push_str(&format!(" {}", ago(now, at)));
        }
    }
    out.push('\n');
    let targets = status["targets"].as_array().cloned().unwrap_or_default();
    if targets.is_empty() {
        out.push_str("No targets: no machines or instances use it yet.\n");
    }
    for target in targets {
        let used = target["last_used_ms"]
            .as_u64()
            .map_or("never used".to_owned(), |at| {
                format!("used {}", ago(now, at))
            });
        out.push_str(&format!(
            "  {:<40} {:<8} {}, {} requests, {} in / {} out tokens{}\n",
            target["id"].as_str().unwrap_or("?"),
            target["state"].as_str().unwrap_or("?"),
            used,
            target["requests"].as_u64().unwrap_or(0),
            target["input_tokens"].as_u64().unwrap_or(0),
            target["output_tokens"].as_u64().unwrap_or(0),
            target["error"]
                .as_str()
                .map(|e| format!(" ({e})"))
                .unwrap_or_default(),
        ));
        let git = target["git_requests"].as_u64().unwrap_or(0);
        let refused = target["git_refused"].as_u64().unwrap_or(0);
        if git > 0 || refused > 0 {
            let used = target["git_last_used_ms"]
                .as_u64()
                .map_or(String::new(), |at| format!(", used {}", ago(now, at)));
            out.push_str(&format!(
                "  {:<40} git: {git} requests, {refused} refused{used}\n",
                ""
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_cover_machines_and_peoples_reported_machines() {
        let machines = vec![(
            "groceries".to_owned(),
            PathBuf::from("/s/machines/groceries"),
        )];
        let served = |name: &str, claude, git| Served {
            name: name.into(),
            claude,
            git,
            shared: Default::default(),
        };
        let people = vec![served("ana", true, true), served("eve", false, true)];
        let mut reported = BTreeMap::new();
        reported.insert("ana".to_owned(), vec!["shop".to_owned()]);
        reported.insert("eve".to_owned(), vec!["x".to_owned()]);
        // Not in this registry (unregistered, or with their own logins): none.
        reported.insert("bo".to_owned(), vec!["lab".to_owned()]);
        let targets = targets(&machines, &Default::default(), &people, &reported);
        let ids: Vec<_> = targets
            .iter()
            .map(|t| {
                (
                    t.id.as_str(),
                    t.inside.display().to_string(),
                    (t.claude, t.git),
                )
            })
            .collect();
        assert_eq!(
            ids,
            vec![
                ("machine:groceries", MOUNT.into(), (true, true)),
                ("instance:ana/machine:shop", MOUNT.into(), (true, true)),
                ("instance:eve/machine:x", MOUNT.into(), (false, true)),
            ]
        );
        assert_eq!(targets[0].dir, Path::new("/s/machines/groceries/claude"));
        assert!(
            targets[1]
                .dir
                .ends_with("vendetta/people/ana/targets/machines/shop"),
            "{}",
            targets[1].dir.display()
        );
    }

    #[test]
    fn person_machine_reports_say_when_they_change() {
        assert!(set_instance_machines(
            "test-ana",
            vec!["b".into(), "a".into()]
        ));
        assert!(!set_instance_machines(
            "test-ana",
            vec!["a".into(), "b".into()]
        ));
        assert!(set_instance_machines("test-ana", vec!["a".into()]));
    }

    #[test]
    fn a_person_gets_a_bounded_number_of_machines() {
        let listed: Vec<String> = (0..10).map(|i| format!("l{i}")).collect();
        set_instance_machines("test-many", listed);
        for i in 0..6 {
            request_instance_machine("test-many", &format!("r{i}")).unwrap();
        }
        // Listed and requested count together.
        let refused = request_instance_machine("test-many", "r6").unwrap_err();
        assert!(refused.to_string().contains("at most 16"), "{refused}");
        // One they already have is no new machine.
        assert!(request_instance_machine("test-many", "l3").is_ok());
        assert!(request_instance_machine("test-many", "r2").is_ok());
    }

    #[test]
    fn shared_servers_in_use_are_summed_over_a_persons_host_and_machines() {
        let report = json!({"source": {}, "targets": [
            {"id": "instance:ana", "instance": "ana", "mcp_in_use": {"gate": 2, "web": 0}},
            {"id": "instance:ana/machine:shop", "instance": "ana", "machine": "shop", "mcp_in_use": {"gate": 1}},
            {"id": "instance:bo", "instance": "bo", "mcp_in_use": {"gate": 5}},
            {"id": "machine:blog", "machine": "blog", "mcp_in_use": {"gate": 1}},
        ]});
        assert!(valid(&report));
        let ana = in_use_of(&report, "ana");
        assert_eq!((ana["gate"], ana["web"]), (3, 0));
        assert_eq!(
            in_use_of(&report, crate::claude_proxy::shared_tools::MACHINES)["gate"],
            1
        );
        assert!(!valid(&json!({"source": {}, "targets": [
            {"id": "x", "mcp_in_use": {"gate": "/bin/gate"}},
        ]})));
    }

    #[test]
    fn reports_are_kept_only_in_their_shape_and_never_carry_more() {
        let good = json!({"source": {"present": true, "expires_ms": 5, "refreshed_ms": null, "refresh": null},
                          "targets": [{"id": "machine:m", "kind": "machine", "instance": null, "machine": "m",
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

    #[test]
    fn the_status_reads_as_text() {
        let now = 10_000_000;
        let status = json!({"plugin": "running",
            "source": {"present": true, "expires_ms": now + 3_600_000, "refreshed_ms": now - 120_000, "refresh": "ok"},
            "targets": [{"id": "machine:groceries", "state": "active", "last_used_ms": now - 5000,
                         "requests": 3, "input_tokens": 10, "output_tokens": 2, "error": null,
                         "git_requests": 4, "git_refused": 1, "git_last_used_ms": now - 60_000}]});
        let text = describe(&status, now);
        assert!(
            text.starts_with("Claude login: present, expires in 60m; last refresh ok 2m ago\n"),
            "{text}"
        );
        assert!(text.contains("machine:groceries"), "{text}");
        assert!(
            text.contains("active   used 5s ago, 3 requests, 10 in / 2 out tokens"),
            "{text}"
        );
        assert!(
            text.contains("git: 4 requests, 1 refused, used 1m ago"),
            "{text}"
        );
        assert!(describe(&json!({"plugin": "unavailable"}), now).contains("not running"));
    }
}
