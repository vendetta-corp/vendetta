//! The worker's half of the Claude proxy: which targets it serves (each
//! machine, each instance's host Claude, and each instance's machines once
//! the instance link reports them), and the status the plugin reports, read
//! by the apps and `muxscope claude-proxy status`. Never a token: the plugin
//! alone reads the admin's login.

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

/// The plugin's name in `[plugins.*]`.
pub const PLUGIN: &str = "claude-proxy";
/// Where an instance's sockets live: made by `instance add` as root.
pub const INSTANCES_ROOT: &str = "/var/lib/muxscope-claude";
/// Where a machine sees its target's folder.
pub const MOUNT: &str = "/run/muxscope-claude";
/// The `muxscope` a machine's processes run, which runs the MCP bridge there.
pub const MACHINE_BRIDGE: &str = "/usr/local/bin/muxscope";
/// Under the peer test seam only: where instances' folders stand in for
/// [`INSTANCES_ROOT`], which tests never touch.
pub const ROOT_TEST_ENV: &str = "MUXSCOPE_CLAUDE_ROOT_TEST";
pub const SOCKET: &str = "claude.sock";
/// What Claude runs with in a target: its native socket mode.
pub const PLACEHOLDER: &str = "ssh-placeholder";
/// Token mode: the forwarder's loopback address inside a machine, and the
/// constant token Claude sends it (the socket names the target).
pub const FORWARD: &str = "127.0.0.1:47111";
pub const TOKEN_MODE_TOKEN: &str = "muxscope-proxy";

/// `muxscope claude-forward`: token mode's forwarder inside a machine, from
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

/// The four variables a target's Claude runs with, its socket at `socket`.
pub fn environment(socket: &Path) -> [(&'static str, String); 4] {
    [
        ("ANTHROPIC_UNIX_SOCKET", socket.display().to_string()),
        ("ANTHROPIC_BASE_URL", "http://localhost".into()),
        ("CLAUDE_CODE_OAUTH_TOKEN", PLACEHOLDER.into()),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1".into()),
    ]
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
    pub uid: u32,
    /// Whether it gets the admin's Claude login, git login, or both.
    pub claude: bool,
    pub git: bool,
    /// The admin's skills and MCP servers picked for it.
    pub shared: crate::shared_tools::Set,
    /// The `muxscope` its processes run, for the MCP bridge.
    pub bridge: Option<PathBuf>,
}

/// An instance the proxy serves: its name, uid, which logins it takes, and
/// what is shared with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Served {
    pub name: String,
    pub uid: u32,
    pub claude: bool,
    pub git: bool,
    pub shared: crate::shared_tools::Set,
    /// Their `muxscope`: `~/.local/bin/muxscope` in their home.
    pub bridge: Option<PathBuf>,
}

/// Where instances' folders are: [`INSTANCES_ROOT`], or the test seam's.
pub fn instances_root() -> PathBuf {
    if std::env::var_os(crate::peers::identity::TEST_ENV).is_some()
        && let Some(root) = std::env::var_os(ROOT_TEST_ENV)
    {
        return PathBuf::from(root);
    }
    PathBuf::from(INSTANCES_ROOT)
}

/// An admin machine's target folder: `<state>/machines/NAME/claude`.
pub fn machine_dir(machine_directory: &Path) -> PathBuf {
    machine_directory.join("claude")
}

pub fn instance_host_dir(instance: &str) -> PathBuf {
    instances_root().join(instance).join("host")
}

pub fn instance_machine_dir(instance: &str, machine: &str) -> PathBuf {
    instances_root()
        .join(instance)
        .join("machines")
        .join(machine)
}

/// A machine's target folder on this side: the admin's under its machine
/// folder; an instance's under its `/var/lib` folder, when that exists (an
/// instance with its own Claude account has none).
pub fn machine_target_dir(machine_directory: &Path, machine: &str) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    if !is_instance(&home) {
        return Some(machine_dir(machine_directory));
    }
    let user = user_name()?;
    instances_root()
        .join(&user)
        .is_dir()
        .then(|| instance_machine_dir(&user, machine))
}

/// This user's login name, which is an instance's name.
fn user_name() -> Option<String> {
    // SAFETY: getpwuid returns a pointer into static storage or null; the
    // name is copied before any other passwd call.
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        if entry.is_null() || (*entry).pw_name.is_null() {
            return None;
        }
        std::ffi::CStr::from_ptr((*entry).pw_name)
            .to_str()
            .ok()
            .map(str::to_owned)
    }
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

/// Each instance's machines, as its link last reported them, with the
/// instance's uid. Set by the instance link; empty until it exists.
type Reported = BTreeMap<String, (u32, Vec<String>)>;

/// Each instance's machines: those its link last listed, and those it asked
/// for (`claude_target`) before its container exists, with its uid.
#[derive(Default)]
struct InstanceMachines {
    listed: BTreeMap<String, (u32, Vec<String>)>,
    requested: BTreeMap<String, (u32, Vec<String>)>,
}

/// An instance has at most this many machine targets, listed and requested
/// together.
const MAX_INSTANCE_MACHINES: usize = 16;

fn instance_machines() -> &'static Mutex<InstanceMachines> {
    static MACHINES: OnceLock<Mutex<InstanceMachines>> = OnceLock::new();
    MACHINES.get_or_init(Mutex::default)
}

fn merged(known: &InstanceMachines) -> Reported {
    let mut merged = known.listed.clone();
    for (instance, (uid, machines)) in &known.requested {
        let entry = merged.entry(instance.clone()).or_insert((*uid, Vec::new()));
        if entry.0 == *uid {
            entry.1.extend(machines.iter().cloned());
            entry.1.sort();
            entry.1.dedup();
        }
    }
    merged
}

/// The admin's link's listing of one instance's machines. A requested
/// machine that is listed is no longer only requested. Returns whether the
/// targets changed, so the caller publishes `claude_proxy_targets`.
pub fn set_instance_machines(instance: &str, uid: u32, mut machines: Vec<String>) -> bool {
    machines.retain(|machine| muxscope_protocol::valid_machine_name(machine));
    machines.sort();
    machines.dedup();
    machines.truncate(MAX_INSTANCE_MACHINES);
    let mut known = instance_machines().lock().unwrap();
    let before = merged(&known);
    if let Some((_, requested)) = known.requested.get_mut(instance) {
        requested.retain(|machine| !machines.contains(machine));
    }
    known.listed.insert(instance.to_owned(), (uid, machines));
    merged(&known) != before
}

/// An instance asks for its machine's target before the container exists
/// (the peer method `claude_target`). Returns the target's folder, and
/// whether the targets changed.
pub fn request_instance_machine(
    instance: &str,
    uid: u32,
    machine: &str,
) -> Result<(PathBuf, bool)> {
    anyhow::ensure!(
        muxscope_protocol::valid_machine_name(machine),
        "claude_target: {machine:?} is not a machine name"
    );
    let mut known = instance_machines().lock().unwrap();
    let before = merged(&known);
    let entry = known
        .requested
        .entry(instance.to_owned())
        .or_insert((uid, Vec::new()));
    if entry.0 != uid {
        *entry = (uid, Vec::new());
    }
    let total = before
        .get(instance)
        .filter(|(known_uid, _)| *known_uid == uid)
        .map_or(0, |(_, machines)| machines.len());
    let already = before
        .get(instance)
        .is_some_and(|(_, machines)| machines.iter().any(|name| name == machine));
    if !already {
        anyhow::ensure!(
            total < MAX_INSTANCE_MACHINES,
            "claude_target: an instance has at most {MAX_INSTANCE_MACHINES} machines"
        );
        entry.1.push(machine.to_owned());
    }
    let changed = merged(&known) != before;
    Ok((instance_machine_dir(instance, machine), changed))
}

/// Whether this user's Muxscope is an instance, which uses the admin's
/// proxy and serves none.
pub fn is_instance(home: &Path) -> bool {
    home.join(crate::instances::setup::STAMP).exists()
}

/// Every target, from the machines, the instance registry, and the
/// instances' reported machines. An instance with its own Claude account
/// (`claude = "own"`) and git (`git = "own"`) has none.
pub fn targets(
    machines: &[(String, PathBuf)],
    machines_shared: &crate::shared_tools::Set,
    instances: &[Served],
    reported: &Reported,
    my_uid: u32,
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
            uid: my_uid,
            claude: true,
            git: true,
            shared: machines_shared.clone(),
            bridge: Some(MACHINE_BRIDGE.into()),
        });
    }
    for served in instances {
        let (instance, uid) = (&served.name, &served.uid);
        targets.push(Target {
            id: format!("instance:{instance}"),
            kind: "instance",
            instance: Some(instance.clone()),
            machine: None,
            dir: instance_host_dir(instance),
            inside: instance_host_dir(instance),
            uid: *uid,
            claude: served.claude,
            git: served.git,
            shared: served.shared.clone(),
            bridge: served.bridge.clone(),
        });
        // Its machines, as its link reported them, only under the uid this
        // registry has for it. The listener's directory check already refuses
        // a link from a uid nobody registered; the proxy does not rely on it.
        let Some((reported_uid, machines)) = reported.get(instance) else {
            continue;
        };
        if reported_uid != uid {
            continue;
        }
        for machine in machines {
            targets.push(Target {
                id: format!("instance:{instance}/machine:{machine}"),
                kind: "machine",
                instance: Some(instance.clone()),
                machine: Some(machine.clone()),
                dir: instance_machine_dir(instance, machine),
                inside: MOUNT.into(),
                uid: *uid,
                claude: served.claude,
                git: served.git,
                shared: served.shared.clone(),
                bridge: Some(MACHINE_BRIDGE.into()),
            });
        }
    }
    targets
}

/// The worker's current targets: none on an instance.
pub fn current_targets() -> Result<Vec<Target>> {
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    if is_instance(&home) {
        return Ok(Vec::new());
    }
    let state = muxscope_protocol::state_directory();
    let settings = match crate::machines::link::links() {
        Some(links) => links.settings()?,
        None => crate::machines::settings(None)?,
    };
    let machines = settings
        .projects
        .keys()
        .filter_map(|name| {
            crate::machines::Machine::new(&settings, name, &state)
                .ok()
                .map(|machine| (name.clone(), machine.directory))
        })
        .collect::<Vec<_>>();
    let instances = served_instances(&state)?;
    // SAFETY: getuid has no failure mode.
    let my_uid = unsafe { libc::getuid() };
    let reported = merged(&instance_machines().lock().unwrap());
    let machines_shared = crate::shared_tools::picked_for(crate::shared_tools::MACHINES);
    let mut targets = targets(&machines, &machines_shared, &instances, &reported, my_uid);
    // A machine's own skill or server of a name wins, as a person's does.
    for target in &mut targets {
        if let Some(machine) = &target.machine {
            let person = target
                .instance
                .as_deref()
                .unwrap_or(crate::shared_tools::MACHINES);
            target.shared =
                crate::shared_tools::without_machine_clashes(&target.shared, person, machine);
        }
    }
    Ok(targets)
}

/// The instances the proxy serves: this registry's ready ones that use the
/// admin's Claude or git login, by name and uid. Under the core's test seam,
/// where every worker runs as one user and no registry is made, the seam's
/// directory stands in for the registry: its people besides the admin, at
/// their uid, with both logins.
fn served_instances(state: &Path) -> Result<Vec<Served>> {
    if std::env::var_os(crate::peers::identity::TEST_ENV).is_some() {
        let directory = crate::peers::identity::directory(state, None)?;
        return Ok(directory
            .people
            .into_iter()
            .filter(|person| !person.admin)
            .map(|person| Served {
                shared: crate::shared_tools::picked_for(&person.name),
                // Every worker of the seam runs this install.
                bridge: std::env::current_exe().ok(),
                name: person.name,
                uid: person.uid,
                claude: true,
                git: true,
            })
            .collect());
    }
    Ok(crate::instances::registry::Store::peek(state)?
        .instances
        .into_iter()
        .filter(|instance| instance.state == crate::instances::registry::State::Ready)
        .filter_map(|instance| {
            Some(Served {
                uid: instance.uid?,
                claude: instance.claude == crate::instances::registry::Claude::Proxy,
                git: instance.git == crate::instances::registry::Git::Proxy,
                shared: crate::shared_tools::picked_for(&instance.name),
                bridge: home_of(&instance.name).map(|home| home.join(".local/bin/muxscope")),
                name: instance.name,
            })
        })
        .filter(|served| served.claude || served.git || !served.shared.is_empty())
        .collect())
}

/// A user's home, from the password database.
fn home_of(name: &str) -> Option<PathBuf> {
    let name = std::ffi::CString::new(name).ok()?;
    // SAFETY: getpwnam returns a pointer into static storage or null; the
    // home is copied before any other passwd call.
    unsafe {
        let entry = libc::getpwnam(name.as_ptr());
        if entry.is_null() || (*entry).pw_dir.is_null() {
            return None;
        }
        std::ffi::CStr::from_ptr((*entry).pw_dir)
            .to_str()
            .ok()
            .map(PathBuf::from)
    }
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
                "present" | "expires_ms" | "refreshed_ms" | "refresh"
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
    anyhow::ensure!(
        valid(&report),
        "claude_proxy_report takes {{source, targets}}"
    );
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
/// machines for [`crate::shared_tools::MACHINES`].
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
            .unwrap_or(crate::shared_tools::MACHINES);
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

/// `muxscope claude-proxy status [--json]`.
pub fn status_command(json_output: bool) -> Result<()> {
    let client = muxscope_protocol::Client::connect(
        &muxscope_protocol::socket_path()?,
        "claude-proxy-status",
    )
    .context("The worker is not running: muxscope notify start")?;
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
    fn targets_cover_machines_instances_and_their_reported_machines() {
        let machines = vec![(
            "groceries".to_owned(),
            PathBuf::from("/s/machines/groceries"),
        )];
        let served = |name: &str, uid, claude, git| Served {
            name: name.into(),
            uid,
            claude,
            git,
            shared: Default::default(),
            bridge: None,
        };
        let instances = vec![
            served("ana", 1001, true, true),
            served("eve", 1002, false, true),
        ];
        let mut reported = BTreeMap::new();
        reported.insert("ana".to_owned(), (1001, vec!["shop".to_owned()]));
        // A report naming another uid is not this instance's.
        reported.insert("eve".to_owned(), (1999, vec!["x".to_owned()]));
        // Not in this registry (unregistered, or with its own account): none.
        reported.insert("bo".to_owned(), (1003, vec!["lab".to_owned()]));
        let targets = targets(&machines, &Default::default(), &instances, &reported, 1000);
        let ids: Vec<_> = targets
            .iter()
            .map(|t| {
                (
                    t.id.as_str(),
                    t.dir.display().to_string(),
                    t.inside.display().to_string(),
                    t.uid,
                    (t.claude, t.git),
                )
            })
            .collect();
        type Row<'a> = (&'a str, String, String, u32, (bool, bool));
        let expected: Vec<Row> = vec![
            (
                "machine:groceries",
                "/s/machines/groceries/claude".into(),
                MOUNT.into(),
                1000,
                (true, true),
            ),
            (
                "instance:ana",
                "/var/lib/muxscope-claude/ana/host".into(),
                "/var/lib/muxscope-claude/ana/host".into(),
                1001,
                (true, true),
            ),
            (
                "instance:ana/machine:shop",
                "/var/lib/muxscope-claude/ana/machines/shop".into(),
                MOUNT.into(),
                1001,
                (true, true),
            ),
            (
                "instance:eve",
                "/var/lib/muxscope-claude/eve/host".into(),
                "/var/lib/muxscope-claude/eve/host".into(),
                1002,
                (false, true),
            ),
        ];
        assert_eq!(ids, expected);
    }

    #[test]
    fn instance_machine_reports_say_when_they_change() {
        assert!(set_instance_machines(
            "test-ana",
            5,
            vec!["b".into(), "a".into()]
        ));
        assert!(!set_instance_machines(
            "test-ana",
            5,
            vec!["a".into(), "b".into()]
        ));
        assert!(set_instance_machines("test-ana", 5, vec!["a".into()]));
    }

    #[test]
    fn an_instance_gets_a_bounded_number_of_machines() {
        let listed: Vec<String> = (0..10).map(|i| format!("l{i}")).collect();
        set_instance_machines("test-many", 7, listed);
        for i in 0..6 {
            request_instance_machine("test-many", 7, &format!("r{i}")).unwrap();
        }
        // Listed and requested count together.
        let refused = request_instance_machine("test-many", 7, "r6").unwrap_err();
        assert!(refused.to_string().contains("at most 16"), "{refused}");
        // One it already has is no new machine.
        assert!(request_instance_machine("test-many", 7, "l3").is_ok());
        assert!(request_instance_machine("test-many", 7, "r2").is_ok());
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
        assert_eq!(in_use_of(&report, crate::shared_tools::MACHINES)["gate"], 1);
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

    #[test]
    fn the_environment_is_claudes_socket_mode() {
        let env = environment(Path::new("/run/muxscope-claude/claude.sock"));
        assert_eq!(
            env[0],
            (
                "ANTHROPIC_UNIX_SOCKET",
                "/run/muxscope-claude/claude.sock".into()
            )
        );
        assert_eq!(
            env[2],
            ("CLAUDE_CODE_OAUTH_TOKEN", "ssh-placeholder".into())
        );
    }
}
