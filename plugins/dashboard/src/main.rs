//! The apps' Overview as a plugin page (docs/dev/plugin-ui.md): reads the
//! worker's `overview` and `teams` when agents, project files, tasks, or
//! teams change, at most every 300 ms and at least each minute, and
//! publishes the page and its nav entry. The apps draw and filter it; this
//! plugin holds no state of its own.
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use vendetta_plugin_rt::plugin_table;
use vendetta_protocol::Topic;
use vendetta_protocol_rt::{Client, Heartbeat, QUIET};

mod page;
mod resources;

/// The shortest time between two reads.
const SETTLE: Duration = Duration::from_millis(300);
/// The longest: ages, runs, and tasks move on by the clock.
const RECHECK: Duration = Duration::from_secs(60);
/// How soon a read that failed is made again.
const RETRY: Duration = Duration::from_secs(5);
const CALL_TIME: Duration = Duration::from_secs(30);
/// How often the Resources card's figures are read, while that plugin runs. An
/// owned test worker shortens it with `VENDETTA_TEST_DASHBOARD_RESOURCES_MS`.
fn resources_every() -> Duration {
    vendetta_protocol::timer("DASHBOARD_RESOURCES", Duration::from_secs(10))
}

/// The apps' Overview: your agents in lanes by what they need, with filters and notices.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled", default)]
    #[schemars(skip)]
    _enabled: Option<bool>,
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-dashboard", run);
}

/// Every chat's managers by conversation key, as `teams` lists them.
fn managers(client: &Client) -> Result<HashMap<String, Vec<String>>> {
    let teams = client.call_timeout("teams", json!({}), CALL_TIME)?;
    Ok(serde_json::from_value(teams["managers"].clone()).unwrap_or_default())
}

/// The Resources plugin's `summary`, or nothing while it does not run.
fn resources_summary(client: &Client) -> Value {
    client
        .call_timeout(
            "service_call",
            json!({"service": "resources", "method": "summary", "deadline_ms": 5000}),
            Duration::from_secs(6),
        )
        .map(resources::shown)
        .unwrap_or(Value::Null)
}

/// Reads the overview and publishes the overview and projects pages, and the
/// nav entry when what its badge counts changed.
fn publish(client: &Client, badge: &mut Option<Vec<String>>, resources: &Value) -> Result<()> {
    let overview: Value = client.call_timeout("overview", json!({}), CALL_TIME)?;
    let projects_list = client
        .call_timeout("list_projects", json!({}), CALL_TIME)
        .unwrap_or(Value::Null);
    let pins = client
        .call_timeout("pins", json!({}), CALL_TIME)
        .unwrap_or(Value::Null);
    let mut built = page::build_with(&overview, &managers(client)?, &projects_list);
    resources::add(&mut built.page, resources);
    client.call_timeout("ui_set_page", built.page, CALL_TIME)?;
    let projects_page = page::build_projects(&overview, &projects_list, &pins);
    client.call_timeout("ui_set_page", projects_page, CALL_TIME)?;
    if badge.as_ref() != Some(&built.needs) {
        client.call_timeout(
            "ui_set_contributions",
            json!({"contributions": page::contributions(&built.needs)}),
            CALL_TIME,
        )?;
        *badge = Some(built.needs);
    }
    Ok(())
}

/// [`publish`], or while the worker does not answer in time the pages of
/// before: whether it published. Only a lost connection is an error.
fn refresh(client: &Client, badge: &mut Option<Vec<String>>, resources: &Value) -> Result<bool> {
    match publish(client, badge, resources) {
        Ok(()) => Ok(true),
        Err(error) if client.closed() => Err(error),
        Err(error) => {
            eprintln!("Overview not published: {error:#}");
            Ok(false)
        }
    }
}

/// Handles a plugin UI call on `dashboard` (such as pinning a project).
fn answer_call(client: &Client, call: u64) -> Result<bool> {
    let Ok(taken) = client.call_timeout("ui_take", json!({"call": call}), CALL_TIME) else {
        return Ok(false);
    };
    let owner = taken["caller"]["owner"] == true;
    let action = taken["action"].as_str().unwrap_or_default();
    let reply = match action {
        "pin_project" if !owner => {
            json!({"call": call, "error": "Only the owner can pin projects"})
        }
        "pin_project" => {
            let project = taken["args"]["project"].as_str().unwrap_or_default();
            let pinned = taken["args"]["pinned"].as_bool().unwrap_or(true);
            if project.is_empty() {
                json!({"call": call, "error": "Missing project name"})
            } else {
                match client.call_timeout(
                    "set_pin",
                    json!({"project": project, "pinned": pinned}),
                    CALL_TIME,
                ) {
                    Ok(_) => json!({
                        "call": call,
                        "result": {"notice": if pinned { format!("Pinned {project}") } else { format!("Unpinned {project}") }}
                    }),
                    Err(error) => json!({"call": call, "error": format!("{error:#}")}),
                }
            }
        }
        _ => json!({"call": call, "error": "Unknown action"}),
    };
    let changed = reply.get("result").is_some();
    let _ = client.call_timeout("ui_reply", reply, CALL_TIME);
    Ok(changed)
}

fn run() -> Result<()> {
    let explicit = vendetta_plugin_rt::config_flag(
        "vendetta-dashboard",
        env!("CARGO_PKG_VERSION"),
        "The Vendetta apps' Overview; started by the notification worker",
    );
    vendetta_protocol_rt::supervise()?;
    let config = plugin_table::<Settings>(explicit.as_deref(), "dashboard")?;
    config.settings.context("Configure [plugins.dashboard]")?;
    let client = Client::from_env("dashboard")?;
    client.subscribe(&[
        Topic::Agents,
        Topic::History,
        Topic::ProjectFiles,
        Topic::Projects,
        Topic::Pins,
        Topic::Tasks,
        Topic::Teams,
        Topic::UiCalls,
        Topic::Resync,
    ])?;
    let mut badge = None;
    let mut summary = resources_summary(&client);
    let mut summary_read = Instant::now();
    let mut failed = !refresh(&client, &mut badge, &summary)?;
    client.call("report_health", json!({"state": "running"}))?;
    let heartbeat = Heartbeat::new("dashboard", Duration::from_secs(120));
    let mut read = Instant::now();
    let mut dirty = false;
    let every = resources_every();
    while heartbeat.running(&client)? {
        let due = settles(failed, dirty)
            .saturating_sub(read.elapsed())
            .min(every.saturating_sub(summary_read.elapsed()))
            .min(QUIET);
        if let Some(first) = client.next_event(due)? {
            for event in std::iter::once(first).chain(client.drain_events()?) {
                match event {
                    vendetta_protocol::Event::UiCall { call, plugin } if plugin == "dashboard" => {
                        dirty |= answer_call(&client, call)?;
                    }
                    _ => dirty = true,
                }
            }
        }
        // The wait counts against no call to the worker.
        heartbeat.beat();
        if summary_read.elapsed() >= every {
            summary_read = Instant::now();
            let fresh = resources_summary(&client);
            dirty |= fresh != summary;
            summary = fresh;
        }
        if read.elapsed() >= settles(failed, dirty) {
            read = Instant::now();
            dirty = false;
            failed = !refresh(&client, &mut badge, &summary)?;
            if failed {
                read = Instant::now();
            }
        }
    }
    Ok(())
}

/// How long after the last read the next one comes.
fn settles(failed: bool, dirty: bool) -> Duration {
    match (failed, dirty) {
        (true, _) => RETRY,
        (false, true) => SETTLE,
        (false, false) => RECHECK,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("dashboard");
    }

    /// A client of a stand-in worker whose calls `answer` serves until it
    /// gives none, and then every call it was asked.
    fn served(
        mut answer: impl FnMut(&str, &Value) -> Option<Result<Value, String>> + Send + 'static,
    ) -> (Client, std::thread::JoinHandle<Vec<(String, Value)>>) {
        use std::{io::BufReader, os::unix::net::UnixListener};
        use vendetta_protocol::{Frame, PROTOCOL, read_frame, write_frame};

        // Short, as macOS's own temporary folder leaves a socket's path little room.
        let id = vendetta_protocol_rt::process::uuid().unwrap();
        let dir = std::env::temp_dir().join(format!("vd-{}", &id[..13]));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("s");
        let listener = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);
            let mut recorded = Vec::new();
            while let Ok(Some(Frame::Request { id, method, params })) = read_frame(&mut reader) {
                let answered = if method == "hello" {
                    Some(Ok(
                        json!({"protocol": PROTOCOL, "tmux_socket": "/tmp/tmux"}),
                    ))
                } else {
                    let answered = answer(&method, &params);
                    recorded.push((method, params));
                    answered
                };
                let Some(answered) = answered else {
                    break;
                };
                let (result, error) = match answered {
                    Ok(result) => (Some(result), None),
                    Err(error) => (None, Some(error)),
                };
                write_frame(&mut writer, &Frame::Response { id, result, error }).unwrap();
            }
            recorded
        });
        let client = Client::connect(&sock, "dashboard").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        (client, server)
    }

    #[test]
    fn answer_call_skips_failed_ui_take_and_continues() {
        let (client, server) = served(|method, params| {
            Some(match method {
                "ui_take" if params["call"] == 1 => Err("Unknown ui call".into()),
                "ui_take" => Ok(json!({
                    "action": "pin_project",
                    "caller": {"owner": true},
                    "args": {"project": "web", "pinned": true},
                })),
                "set_pin" | "ui_reply" => Ok(json!({})),
                other => panic!("unexpected method {other}"),
            })
        });
        assert!(!answer_call(&client, 1).unwrap());
        assert!(answer_call(&client, 2).unwrap());
        drop(client);

        let recorded = server.join().unwrap();
        let methods: Vec<&str> = recorded.iter().map(|(method, _)| method.as_str()).collect();
        assert_eq!(methods, ["ui_take", "ui_take", "set_pin", "ui_reply"]);
    }

    /// The pages of before stay, and the plugin with them, until a read is
    /// answered; it ends with its worker.
    #[test]
    fn an_overview_that_fails_is_read_again_and_ends_nothing() {
        let mut reads = 0;
        let (client, server) = served(move |method, _| {
            reads += usize::from(method == "overview");
            match (method, reads) {
                ("overview", 1) => Some(Err("Control request overview timed out".into())),
                (_, 3) => None,
                _ => Some(Ok(json!({}))),
            }
        });
        let mut badge = None;
        assert!(!refresh(&client, &mut badge, &Value::Null).unwrap());
        assert!(badge.is_none());
        assert!(refresh(&client, &mut badge, &Value::Null).unwrap());
        assert!(badge.is_some());
        refresh(&client, &mut badge, &Value::Null).unwrap_err();
        let recorded = server.join().unwrap();
        let pages = recorded
            .iter()
            .filter(|(method, _)| method == "ui_set_page");
        assert_eq!(pages.count(), 2);
    }
}
