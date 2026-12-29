//! Who an alert or a Live Activity belongs to (docs/protocol.md, "Alerts"):
//! the agent among the caller and its ancestors, else the agent its `agent`
//! names, else the supervised plugin that called, else the calling process,
//! named by its systemd unit or program.

use serde_json::Value;
use std::{collections::HashMap, path::Path};
use vendetta_protocol::rpc::alerts::{Origin, OriginKind};

/// The longest name an origin keeps, in characters.
const MAX_NAME_CHARS: usize = 64;

/// Interpreters whose script, when argv names one, names the process.
const INTERPRETERS: &[&str] = &[
    "node", "bun", "deno", "bash", "sh", "zsh", "fish", "ruby", "perl",
];

/// What the caller is, as the worker sees it at one call.
pub(crate) struct Caller<'a> {
    /// The connection's peer.
    pub(crate) peer: u32,
    /// The supervised plugin the peer is, if any.
    pub(crate) plugin: Option<String>,
    /// The caller's `agent` parameter.
    pub(crate) agent: Option<&'a str>,
}

/// An agent's origin from its listing or history entry.
pub(crate) fn agent(entry: &Value) -> Option<Origin> {
    let key = entry["conversation_key"]
        .as_str()
        .filter(|key| !key.is_empty())?;
    let name = ["title", "project", "provider"]
        .iter()
        .filter_map(|field| entry[*field].as_str())
        .map(str::trim)
        .find(|name| !name.is_empty())
        .unwrap_or("agent");
    Some(Origin {
        kind: OriginKind::Agent,
        name: bounded(name),
        conversation_key: Some(key.to_owned()),
        computer: None,
        target: None,
    })
}

/// The entry an `agent` parameter names: a conversation key, or a process key
/// read as its conversation, of a live agent (not exited) or, unless
/// `live_only`, a recorded conversation. None for an unknown or unusable key.
pub(crate) fn named<'a>(
    reference: &str,
    live: &'a [Value],
    history: &'a [Value],
    live_only: bool,
) -> Option<&'a Value> {
    let reference = reference.trim();
    if reference.is_empty() {
        return None;
    }
    let matches = |entry: &&Value| {
        (entry["conversation_key"] == reference || entry["process_key"] == reference)
            && entry["conversation_key"]
                .as_str()
                .is_some_and(|key| !key.is_empty())
    };
    let running = live
        .iter()
        .filter(|entry| entry["state"].as_str() != Some("exited"))
        .find(matches);
    if running.is_some() || live_only {
        return running;
    }
    live.iter().chain(history).find(matches)
}

/// The origin of a caller no agent claims: its plugin, else its process.
pub(crate) fn source(peer: u32, plugin: Option<String>) -> Origin {
    match plugin {
        Some(name) => Origin {
            kind: OriginKind::Plugin,
            name: bounded(&name),
            conversation_key: None,
            computer: None,
            target: None,
        },
        None => Origin {
            kind: OriginKind::Process,
            name: bounded(&process(peer)),
            conversation_key: None,
            computer: None,
            target: None,
        },
    }
}

/// What a process is called: the systemd unit it runs in, else its program.
/// When the peer is the `vendetta` CLI, the process that ran it is meant.
pub(crate) fn process(peer: u32) -> String {
    let caller = if is_cli(peer) {
        vendetta_protocol_rt::process::info(peer)
            .map(|(parent, _)| parent)
            .filter(|parent| *parent > 1)
            .unwrap_or(peer)
    } else {
        peer
    };
    let cgroup = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok();
    // The CLI as a unit's own main process has the user manager as parent,
    // which runs in no service: the CLI's unit is then the caller's.
    if let Some(unit) = cgroup(caller)
        .and_then(|c| unit(&c))
        .or_else(|| cgroup(peer).and_then(|c| unit(&c)))
    {
        return unit;
    }
    let executable = vendetta_protocol_rt::process::executable(caller);
    let argv: Vec<String> = vendetta_protocol_rt::process::command_line(caller)
        .unwrap_or_default()
        .split(|byte| *byte == 0)
        .filter(|arg| !arg.is_empty())
        .map(|arg| String::from_utf8_lossy(arg).into_owned())
        .collect();
    program(executable.as_deref(), &argv).unwrap_or_else(|| "process".into())
}

fn is_cli(pid: u32) -> bool {
    let name = |path: &Path| {
        path.file_name().map(|name| {
            name.to_string_lossy()
                .trim_end_matches(" (deleted)")
                .to_owned()
        })
    };
    let Some(peer) = vendetta_protocol_rt::process::executable(pid)
        .as_deref()
        .and_then(name)
    else {
        return false;
    };
    peer == "vendetta"
        || std::env::current_exe()
            .ok()
            .as_deref()
            .and_then(name)
            .is_some_and(|own| own == peer)
}

/// The innermost `*.service` of a `/proc/PID/cgroup`, without `.service`;
/// none inside a scope (a terminal, a login) or the user manager itself.
pub(crate) fn unit(cgroup: &str) -> Option<String> {
    let path = cgroup
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .or_else(|| cgroup.lines().find_map(|line| line.splitn(3, ':').nth(2)))?;
    for part in path.trim().rsplit('/') {
        if part.ends_with(".scope") || part.ends_with(".slice") {
            return None;
        }
        if let Some(name) = part.strip_suffix(".service")
            && !name.is_empty()
            && !name.starts_with("user@")
        {
            return Some(name.to_owned());
        }
    }
    None
}

/// A program's name: its executable's file name, or for an interpreter the
/// script argv names.
pub(crate) fn program(executable: Option<&Path>, argv: &[String]) -> Option<String> {
    let file = |text: &str| {
        Path::new(text)
            .file_name()
            .map(|name| {
                name.to_string_lossy()
                    .trim_end_matches(" (deleted)")
                    .to_owned()
            })
            .filter(|name| !name.is_empty())
    };
    let exe = executable
        .and_then(|path| file(&path.to_string_lossy()))
        .or_else(|| argv.first().and_then(|arg| file(arg)))?;
    let interpreter = |name: &str| INTERPRETERS.contains(&name) || name.starts_with("python");
    let launched = argv.first().and_then(|arg| file(arg));
    if !interpreter(&exe) && !launched.as_deref().is_some_and(interpreter) {
        return Some(exe);
    }
    let runner = matches!(exe.as_str(), "bun" | "deno");
    for (index, arg) in argv.iter().enumerate().skip(1) {
        match arg.as_str() {
            // Code or a module, not a script.
            "-c" | "-e" | "-m" | "-p" | "--eval" | "--print" | "-" | "--" => break,
            "run" if runner && index == 1 => continue,
            option if option.starts_with('-') => continue,
            script => return file(script).or(Some(exe)),
        }
    }
    Some(exe)
}

fn bounded(name: &str) -> String {
    let name: String = name
        .chars()
        .filter(|ch| !ch.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    if name.trim().is_empty() {
        "process".into()
    } else {
        name.trim().to_owned()
    }
}

/// Who `caller` is, first match wins: the agent among the peer and its
/// ancestors, the agent `agent` names (a live one alone when `live_only`),
/// the plugin, the process. `history` is read only when `agent` is needed.
pub(crate) fn credit(
    caller: Caller,
    live: &[Value],
    processes: &HashMap<u32, (u32, String)>,
    start: impl Fn(u32) -> String,
    history: impl FnOnce() -> Vec<Value>,
    live_only: bool,
) -> Origin {
    if let Some(origin) =
        crate::worker::alerts::caller_entry(caller.peer, processes, live, start).and_then(agent)
    {
        return origin;
    }
    if let Some(reference) = caller.agent.filter(|key| !key.trim().is_empty()) {
        let recorded = if live_only { Vec::new() } else { history() };
        if let Some(origin) = named(reference, live, &recorded, live_only).and_then(agent) {
            return origin;
        }
    }
    source(caller.peer, caller.plugin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn a_unit_is_the_innermost_service_outside_scopes_and_the_user_manager() {
        let unit_of = |path: &str| unit(&format!("0::{path}\n"));
        assert_eq!(
            unit_of(
                "/user.slice/user-1000.slice/user@1000.service/app.slice/bambu-watch-p1p.service"
            )
            .as_deref(),
            Some("bambu-watch-p1p")
        );
        assert_eq!(
            unit_of(
                "/user.slice/user-1000.slice/user@1000.service/app.slice/run-u42.service/payload"
            )
            .as_deref(),
            Some("run-u42"),
            "a delegated sub-group"
        );
        assert_eq!(
            unit_of("/system.slice/backup.service").as_deref(),
            Some("backup")
        );
        for none in [
            "/user.slice/user-1000.slice/user@1000.service/app.slice/app-kitty-1234.scope",
            "/user.slice/user-1000.slice/session-2.scope",
            "/user.slice/user-1000.slice/user@1000.service/init.scope",
            "/user.slice/user-1000.slice/user@1000.service",
            "/",
        ] {
            assert_eq!(unit_of(none), None, "{none}");
        }
        assert_eq!(
            unit("12:pids:/system.slice/cron.service\n").as_deref(),
            Some("cron"),
            "cgroup v1"
        );
        assert_eq!(unit(""), None);
    }

    #[test]
    fn a_program_is_its_executable_or_the_script_an_interpreter_runs() {
        let exe = |path: &str| Some(Path::new(path).to_path_buf());
        let named = |path: &str, argv: &[&str]| program(exe(path).as_deref(), &args(argv));
        assert_eq!(
            named("/usr/bin/curl", &["curl", "x"]).as_deref(),
            Some("curl")
        );
        assert_eq!(
            named(
                "/usr/bin/python3.13",
                &["python3", "-u", "/home/me/watch.py", "--p1p"]
            )
            .as_deref(),
            Some("watch.py")
        );
        assert_eq!(
            named("/usr/bin/python3.13", &["python3", "-m", "http.server"]).as_deref(),
            Some("python3.13"),
            "a module is no script"
        );
        assert_eq!(
            named("/usr/bin/bash", &["bash", "-c", "vendetta alert hi"]).as_deref(),
            Some("bash")
        );
        assert_eq!(
            named("/usr/bin/bash", &["/bin/sh", "./bin/notify.sh"]).as_deref(),
            Some("notify.sh"),
            "sh resolves to another shell"
        );
        assert_eq!(
            named("/usr/bin/bun", &["bun", "run", "scripts/poll.ts"]).as_deref(),
            Some("poll.ts")
        );
        assert_eq!(
            named("/usr/bin/deno", &["deno", "run", "-A", "watch.ts"]).as_deref(),
            Some("watch.ts")
        );
        assert_eq!(named("/usr/bin/node", &["node"]).as_deref(), Some("node"));
        assert_eq!(
            named("/opt/app (deleted)", &["app"]).as_deref(),
            Some("app"),
            "a replaced binary"
        );
        assert_eq!(
            program(None, &args(&["/usr/bin/zsh", "build.zsh"])).as_deref(),
            Some("build.zsh"),
            "argv alone when the executable cannot be read"
        );
        assert_eq!(program(None, &[]), None);
    }

    #[test]
    fn an_agent_parameter_names_a_live_agent_or_a_recorded_conversation() {
        let live = vec![
            json!({"process_key": "P1", "conversation_key": "c1", "title": "Builder", "state": "idle"}),
            json!({"process_key": "P2", "conversation_key": "c2", "title": "", "project": "blog", "state": "exited"}),
        ];
        let history = vec![json!({"process_key": "P3", "conversation_key": "c3", "title": "Old"})];
        let key = |entry: Option<&Value>| entry.map(|entry| entry["conversation_key"].clone());
        assert_eq!(key(named("c1", &live, &history, false)), Some(json!("c1")));
        assert_eq!(
            key(named("P1", &live, &history, true)),
            Some(json!("c1")),
            "a process key"
        );
        assert_eq!(key(named("c3", &live, &history, false)), Some(json!("c3")));
        assert_eq!(key(named("c2", &live, &history, false)), Some(json!("c2")));
        assert_eq!(
            named("c2", &live, &history, true),
            None,
            "an activity needs a live agent"
        );
        assert_eq!(named("c3", &live, &history, true), None);
        assert_eq!(named("nope", &live, &history, false), None);
        assert_eq!(named("  ", &live, &history, false), None);
        assert_eq!(
            agent(&live[0]),
            Some(Origin {
                kind: OriginKind::Agent,
                name: "Builder".into(),
                conversation_key: Some("c1".into()),
                computer: None,
                target: None,
            })
        );
        assert_eq!(
            agent(&live[1]).unwrap().name,
            "blog",
            "untitled: its project"
        );
    }

    #[test]
    fn the_ancestor_agent_beats_the_parameter_which_beats_the_plugin() {
        let key =
            |pid: u32, start: &str| vendetta_protocol::process_key("boot", "claude", pid, start);
        let live = vec![
            json!({"process_key": key(100, "1000"), "conversation_key": "mine", "title": "Mine", "state": "idle"}),
            json!({"process_key": key(900, "9000"), "conversation_key": "other", "title": "Other", "state": "running"}),
        ];
        let processes: HashMap<u32, (u32, String)> = [
            (100, (1, "claude".to_owned())),
            (200, (100, "vendetta".to_owned())),
            (300, (1, "vendetta".to_owned())),
        ]
        .into();
        let start = |pid: u32| format!("{}", pid * 10);
        let credit_of = |peer: u32, agent: Option<&str>, plugin: Option<&str>| {
            credit(
                Caller {
                    peer,
                    plugin: plugin.map(str::to_owned),
                    agent,
                },
                &live,
                &processes,
                start,
                || vec![json!({"conversation_key": "old", "title": "Old"})],
                false,
            )
        };
        let conversation = |origin: Origin| (origin.kind, origin.conversation_key);
        assert_eq!(
            conversation(credit_of(200, Some("other"), None)),
            (OriginKind::Agent, Some("mine".into())),
            "an agent ancestor beats the parameter"
        );
        assert_eq!(
            conversation(credit_of(300, Some("other"), Some("hud"))),
            (OriginKind::Agent, Some("other".into()))
        );
        assert_eq!(
            conversation(credit_of(300, Some("old"), None)),
            (OriginKind::Agent, Some("old".into()))
        );
        let plugin = credit_of(300, Some("gone"), Some("hud"));
        assert_eq!(
            (plugin.kind, plugin.name.as_str(), plugin.conversation_key),
            (OriginKind::Plugin, "hud", None),
            "an unknown key is ignored"
        );
        assert_eq!(credit_of(300, None, None).kind, OriginKind::Process);
        let live_only = credit(
            Caller {
                peer: 300,
                plugin: None,
                agent: Some("old"),
            },
            &live,
            &processes,
            start,
            || panic!("an activity never reads the history"),
            true,
        );
        assert_eq!(live_only.kind, OriginKind::Process);
    }
}
