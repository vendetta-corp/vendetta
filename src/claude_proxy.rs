//! The worker's half of the Claude proxy: which targets it serves (each of
//! the admin's machines, and each person's machines once their link reports
//! them or asks), and the status the plugin reports, read by
//! `vendetta claude-proxy status`. Never a token: the plugin alone reads the
//! admin's login.
//!
//! The same targets, with what the admin shares besides the login, are the
//! tools plugin's (`crate::tools`).

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The admin's name as this person's directory has it; inside a machine, or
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

/// Where a machine sees its target's folder: what the admin shares.
pub const MOUNT: &str = "/run/vendetta-claude";
/// Where a machine reaches the folder's sockets, `claude.sock` and the
/// tools gateway's: its link serves them there (`people::machines::sockets`).
pub const LINK: &str = "/run/vendetta-link/claude";
/// The `vendetta` a machine's processes run, which runs the MCP bridge there.
pub const MACHINE_BRIDGE: &str = "/usr/local/bin/vendetta";
pub const SOCKET: &str = "claude.sock";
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
    /// Where the target's processes reach the sockets in `dir`: [`LINK`]
    /// in a machine, whose link serves them there.
    pub inside: PathBuf,
    /// Whether it gets the admin's Claude login; without it, only what is shared.
    pub claude: bool,
    /// The admin's skills, MCP servers, and tools it gets, as the resolver says.
    pub shared: crate::tools::shared::Set,
    /// The `vendetta` its processes run, for the MCP bridge; none for a
    /// target that takes no tools.
    pub bridge: Option<PathBuf>,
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
/// folder; a person's in their folder, always, served what the admin's
/// resolver gives it.
pub fn machine_target_dir(machine_directory: &Path, machine: &str) -> Option<PathBuf> {
    match crate::people::person::current() {
        Some(person) => Some(person.machine_target(machine)),
        None => Some(machine_dir(machine_directory)),
    }
}

/// Before a machine runs or starts: its target folder exists (Docker would
/// make a missing bind source as root): the admin makes their own; a
/// person's is the admin's proxy's to make.
pub fn prepare_machine(dir: &Path, admin: bool) -> Result<()> {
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

/// What a target gets from the resolver: the admin's Claude login, and the
/// skills and servers shared with it.
fn given(
    store: &crate::people::sharing::Store,
    target: &crate::people::sharing::To,
) -> (bool, crate::tools::shared::Set) {
    use crate::people::sharing::What;
    let mut shared = crate::tools::shared::Set::default();
    let mut claude = false;
    for item in crate::people::sharing::resolve::resolve_in(store, target) {
        match item.what {
            What::Claude => claude = true,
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
    (claude, crate::tools::shared::shareable_now(shared))
}

/// Every target: the admin's machines (always the admin's Claude), and each
/// person's reported machine, each with what the resolver gives it.
pub fn targets(
    machines: &[(String, PathBuf)],
    people: &[String],
    reported: &crate::proxies::Reported,
    store: &crate::people::sharing::Store,
) -> Vec<Target> {
    use crate::people::sharing::To;
    let mut targets = Vec::new();
    for (name, directory) in machines {
        let (_, shared) = given(
            store,
            &To::Project {
                owner: None,
                name: name.clone(),
            },
        );
        targets.push(Target {
            id: format!("machine:{name}"),
            kind: "machine",
            instance: None,
            machine: Some(name.clone()),
            dir: machine_dir(directory),
            inside: LINK.into(),
            claude: true,
            shared,
            bridge: Some(MACHINE_BRIDGE.into()),
        });
    }
    for person in people {
        for machine in reported.get(person).into_iter().flatten() {
            let (claude, shared) = given(
                store,
                &To::Project {
                    owner: Some(person.clone()),
                    name: machine.clone(),
                },
            );
            targets.push(Target {
                id: format!("instance:{person}/machine:{machine}"),
                kind: "machine",
                instance: Some(person.clone()),
                machine: Some(machine.clone()),
                dir: person_machine_dir(person, machine),
                inside: LINK.into(),
                claude,
                shared,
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
                // An attached machine gets its box's proxies.
                .filter(|machine| !machine.attached)
                .map(|machine| (name.clone(), machine.directory))
        })
        .collect::<Vec<_>>();
    let people = served_people(&state)?;
    let reported = crate::proxies::reported_machines();
    let store = crate::people::sharing::store::read(&state)?;
    let mut targets = targets(&machines, &people, &reported, &store);
    // A joined worker's coordinator runs the proxy for all of them, and for
    // its host's agents (`worker::proxies`).
    if crate::worker::proxies::claude() {
        let dir = crate::worker::proxies::dir();
        targets.push(Target {
            id: crate::coordinator::proxies::HOST.into(),
            kind: "worker",
            instance: None,
            machine: None,
            inside: dir.clone(),
            dir,
            claude: true,
            shared: Default::default(),
            bridge: None,
        });
    }
    // The agents this worker starts on its own computer: what the owner
    // picked for `host`, from the tools plugin alone (their Claude login is
    // their own, or the coordinator's above).
    {
        let dir = host_tools_dir();
        let (_, shared) = given(&store, &crate::people::sharing::To::Host);
        targets.push(Target {
            id: HOST_TOOLS.into(),
            kind: "host",
            instance: None,
            machine: None,
            inside: dir.clone(),
            dir,
            claude: false,
            shared,
            bridge: std::env::current_exe().ok(),
        });
    }
    // A machine's own skill or server of a name wins: a person has their own only there.
    for target in &mut targets {
        if let Some(machine) = &target.machine {
            let person = target
                .instance
                .as_deref()
                .unwrap_or(crate::tools::shared::MACHINES);
            target.shared =
                crate::tools::shared::without_machine_clashes(&target.shared, person, machine);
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

/// The Claude proxy's targets: it serves the login to those that get it,
/// and makes every one's folder, which a machine mounts. The host's agents'
/// tools target is the tools plugin's alone.
pub fn targets_value() -> Result<Value> {
    let targets: Vec<Target> = current_targets()?
        .into_iter()
        .filter(|target| target.kind != "host")
        .collect();
    Ok(json!({ "targets": targets }))
}

/// The tools target of the agents this worker starts on its own computer.
pub const HOST_TOOLS: &str = "agents";

/// Its folder: `<state>/tools/host`, whose `shared/plugin` their Claude loads.
pub fn host_tools_dir() -> PathBuf {
    vendetta_protocol::state_directory().join("tools/host")
}

static REPORT: crate::proxies::Report = crate::proxies::Report::new();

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
                                | "machine"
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

/// The plugin's report, kept until the next. Returns whether it changed.
pub fn report(report: Value) -> Result<bool> {
    anyhow::ensure!(valid(&report), "proxy_report takes {{source, targets}}");
    Ok(REPORT.keep(report))
}

/// The plugin ended: its report goes with it.
pub fn forget() {
    REPORT.forget();
}

/// `claude_login`: the latest report, or that the plugin is not running.
pub fn status() -> Value {
    REPORT.status()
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
        let targets = targets(&machines, &people, &reported, &store);
        let ids: Vec<_> = targets
            .iter()
            .map(|t| (t.id.as_str(), t.inside.display().to_string(), t.claude))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("machine:groceries", LINK.into(), true),
                ("instance:ana/machine:shop", LINK.into(), true),
                // No Claude for Eve: her folders come all the same, without it.
                ("instance:eve/machine:x", LINK.into(), false),
                ("instance:eve/machine:y", LINK.into(), false),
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
}
